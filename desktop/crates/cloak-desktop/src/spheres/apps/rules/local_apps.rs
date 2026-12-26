//! Clients without an automatic configuration adapter, including restored Mac apps.
use super::*;

impl WorkspaceWindow {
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
            let action = |edit: AppRuleEdit, label: &'static str| {
                move |t: &mut Self, cx: &mut Context<Self>| {
                    t.run_wire_op(
                        "updating app access",
                        None,
                        true,
                        move |service, generation, _, _| {
                            service.edit_connected_app(generation, id, rev, edit)?;
                            Ok(label.into())
                        },
                        cx,
                    );
                }
            };
            let pause = Btn::view(
                format!("local-pause-{id}"),
                Format::pick(policy.is_paused, "Resume", "Pause"),
                Btn::Ghost,
                disabled || (!can_add && policy.is_paused),
                action(
                    AppRuleEdit::Pause(!policy.is_paused),
                    Format::pick(policy.is_paused, "Access resumed.", "Access paused."),
                ),
                cx,
            )
            .accessibility_label(format!(
                "{} {}",
                Format::pick(policy.is_paused, "Resume", "Pause"),
                app.saved.name
            ));
            let revoke = Btn::view(
                format!("local-remove-{id}"),
                "Disconnect",
                Btn::Ghost,
                disabled,
                action(AppRuleEdit::Unwire, "Key revoked."),
                cx,
            )
            .accessibility_label(format!("Disconnect {}", app.saved.name));
            let scope = if policy.local_only {
                "Local only"
            } else {
                policy
                    .route
                    .map(cloud_route_short_label)
                    .unwrap_or("Default routing")
            };
            let detail = if policy.is_paused {
                format!("Paused · {scope}")
            } else {
                scope.to_owned()
            };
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
