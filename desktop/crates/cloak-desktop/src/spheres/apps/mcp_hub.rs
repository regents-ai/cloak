//! Connected Apps -> External MCP Hub:
//! - Connected MCP Servers with live status dots, tool counts, redaction stats, policy sheet, and
//!   instant enable/disable switches
//! - Popular MCPs responsive 3-column card grid (Zotero, Obsidian, Filesystem, GitHub, Linear,
//!   Notion, Figma, Sentry, Atlassian) with 1-click pre-filled Setup sheets
//! - Manual MCP server setup (`+ Add custom MCP` and `Import mcp.json`)
//! - Strict generation-token fencing (`apps_session_current` + `Slot::McpSnap`/`Slot::McpAction`).

use std::collections::BTreeMap;

use super::state::{AppsPostureStamp, AppsUiState, Slot};
use crate::integration_shell::spawn_bg_apply;
use crate::workspace::WorkspaceWindow;
use cloak_core::external_mcp::{
    ExternalMcpPolicyMode, ExternalMcpTransport, PopularMcpTemplate, sanitize_server_id,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::{ExternalMcpServerView, ExternalMcpSnapshot, ExternalMcpUpsertRequest};
use cloak_ui_kit::{
    BrandMark, Btn, CatalogWorkbench, ConfirmSheet, EmptyState, Format, InputCap, LucideIcon,
    NoticeTone, PageHeader, PostureBanner, Row, SectionTabs, StatusPill, UiSurface,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, h_flex,
    input::{Input, InputState, Textarea, TextareaState},
    switch::Switch,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

const POLICY_CHOICES: &[(ExternalMcpPolicyMode, &str)] = &[
    (ExternalMcpPolicyMode::ReadOnly, "Read-Only"),
    (ExternalMcpPolicyMode::AskEachTime, "Ask Each Time"),
    (ExternalMcpPolicyMode::AutoAllow, "Auto-Allow"),
];

const TRANSPORT_CHOICES: &[(bool, &str)] = &[(false, "Local Stdio"), (true, "Remote HTTPS")];

const MCP_JSON_PLACEHOLDER: &str = r#"{
  "mcpServers": {
    "zotero": { "command": "uvx", "args": ["zotero-mcp"] },
    "obsidian": { "command": "npx", "args": ["-y", "mcp-obsidian", "/path/to/vault"] }
  }
}"#;

/// Active setup / edit modal draft for one external MCP server.
#[derive(Debug, Clone)]
pub struct McpSetupDraft {
    pub is_edit: bool,
    pub title: String,
    pub provider: String,
    pub description: String,
    pub setup_hint: Option<String>,
    pub is_http: bool,
    pub policy: ExternalMcpPolicyMode,
    pub mask_pii: bool,
    pub id_input: Entity<InputState>,
    pub name_input: Entity<InputState>,
    pub cmd_or_url_input: Entity<InputState>,
    pub args_input: Entity<InputState>,
    pub secret_key_input: Entity<InputState>,
    pub secret_val_input: Entity<InputState>,
}

fn icon_for_server(id: &str, requires_network: bool) -> LucideIcon {
    match id {
        "zotero" => LucideIcon::Library,
        "obsidian" => LucideIcon::FileLock,
        "filesystem" => LucideIcon::Folder,
        "github" => LucideIcon::GitBranch,
        "linear" | "notion" | "figma" => LucideIcon::LayoutGrid,
        "sentry" => LucideIcon::Activity,
        "atlassian" => LucideIcon::Compass,
        _ if requires_network => LucideIcon::Globe,
        _ => LucideIcon::Plug,
    }
}

fn server_status_summary(srv: &ExternalMcpServerView) -> (NoticeTone, String) {
    if let Some(reason) = &srv.blocked_reason {
        return (NoticeTone::SecurityOrange, reason.clone());
    }
    if !srv.enabled {
        return (NoticeTone::Neutral, "Disabled · 0 tools active".into());
    }
    if srv.connected {
        let label = if srv.tool_count == srv.enabled_tool_count {
            format!(
                "Connected · {} ready",
                Format::plural(srv.enabled_tool_count, "tool", "tools")
            )
        } else {
            format!(
                "Connected · {} of {} tools ready",
                srv.enabled_tool_count, srv.tool_count
            )
        };
        return (NoticeTone::LiveGreen, label);
    }
    if let Some(err) = &srv.last_error {
        return (
            NoticeTone::SecurityOrange,
            format!("Not connected · {}", Format::end_truncate(err, 72)),
        );
    }
    if srv.tool_count > 0 {
        (
            NoticeTone::Neutral,
            format!(
                "Idle · {} cached — click Refresh to connect",
                Format::plural(srv.tool_count, "tool", "tools")
            ),
        )
    } else {
        (
            NoticeTone::Neutral,
            "Configured · click Refresh to connect and list tools".into(),
        )
    }
}

fn input_field_row(
    label: &'static str,
    id: &'static str,
    state: &Entity<InputState>,
    cx: &App,
) -> Div {
    v_flex()
        .w_full()
        .min_w_0()
        .gap_1()
        .child(UiSurface::quiet(label, cx))
        .child(Input::new(state).id(id).w_full())
}

struct SetupDraftSeed<'a> {
    is_edit: bool,
    title: String,
    provider: String,
    description: String,
    setup_hint: Option<String>,
    id_val: String,
    name_val: String,
    transport: &'a ExternalMcpTransport,
    policy: ExternalMcpPolicyMode,
    mask_pii: bool,
}

fn build_setup_draft(
    seed: SetupDraftSeed<'_>,
    window: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
) -> McpSetupDraft {
    let SetupDraftSeed {
        is_edit,
        title,
        provider,
        description,
        setup_hint,
        id_val,
        name_val,
        transport,
        policy,
        mask_pii,
    } = seed;
    let (is_http, cmd_or_url, args_str, sec_key) = match transport {
        ExternalMcpTransport::Stdio {
            command,
            args,
            env_keys,
        } => (
            false,
            command.clone(),
            args.join(" "),
            env_keys.first().cloned().unwrap_or_default(),
        ),
        ExternalMcpTransport::StreamableHttp { url, header_keys } => (
            true,
            url.clone(),
            String::new(),
            header_keys
                .first()
                .cloned()
                .unwrap_or_else(|| "Authorization".into()),
        ),
    };
    let make_input = |placeholder: &'static str,
                      max: usize,
                      val: String,
                      w: &mut Window,
                      cx: &mut Context<WorkspaceWindow>| {
        let ent = cx.new(|cx| InputCap::capped_input(w, cx, placeholder, max));
        if !val.is_empty() {
            ent.update(cx, |s, cx| s.set_value(val, w, cx));
        }
        ent
    };
    McpSetupDraft {
        is_edit,
        title,
        provider,
        description,
        setup_hint,
        is_http,
        policy,
        mask_pii,
        id_input: make_input("zotero", 48, id_val, window, cx),
        name_input: make_input("Zotero", InputCap::NAME, name_val, window, cx),
        cmd_or_url_input: make_input(
            Format::pick(
                is_http,
                "https://mcp.example.com/mcp",
                "uvx or /path/to/bin",
            ),
            InputCap::PATH,
            cmd_or_url,
            window,
            cx,
        ),
        args_input: make_input("zotero-mcp", InputCap::PATH, args_str, window, cx),
        secret_key_input: make_input(
            Format::pick(is_http, "Authorization", "API_KEY (optional)"),
            InputCap::NAME,
            sec_key,
            window,
            cx,
        ),
        secret_val_input: make_input(
            "Sealed in Cloak vault (optional)",
            InputCap::PATH,
            String::new(),
            window,
            cx,
        ),
    }
}

impl WorkspaceWindow {
    pub(super) fn trigger_mcp_hub_refresh(&self, cx: &mut Context<Self>) {
        let sess = self.session.read(cx);
        if sess.locked {
            return;
        }
        let start_gen = sess.service_generation;
        let Some(my_seq) = self.apps_ui_mut(cx).slot_mut(Slot::McpSnap).refresh_seq() else {
            return;
        };
        let service = self.service.clone();
        spawn_bg_apply(
            cx,
            move || service.external_mcp_snapshot(),
            move |this, snap, cx| {
                if !this.apps_session_current(start_gen, cx) {
                    return;
                }
                this.update_apps_ui(cx, |st| {
                    if st.slot(Slot::McpSnap).is_ready(Some(my_seq)) {
                        st.external_mcp = snap;
                    }
                });
            },
        );
    }

    fn dispatch_mcp_action(
        &self,
        work: impl FnOnce(
            cloak_desktop_service::DesktopService,
        )
            -> Result<(ExternalMcpSnapshot, Option<(NoticeTone, String)>), String>
        + Send
        + 'static,
        cx: &mut Context<Self>,
    ) {
        let sess = self.session.read(cx);
        if sess.locked {
            self.update_apps_ui(cx, |st| {
                st.set_notice(
                    NoticeTone::SecurityOrange,
                    "Unlock Cloak before modifying external MCP servers.",
                );
            });
            return;
        }
        let start_gen = sess.service_generation;
        let my_seq = self.apps_ui_mut(cx).slot_mut(Slot::McpAction).next();
        self.apps_ui_mut(cx).slot_mut(Slot::McpAction).busy = true;
        cx.notify();
        let service = self.service.clone();
        spawn_bg_apply(
            cx,
            move || {
                let res = work(service.clone());
                let fallback_snap = service.external_mcp_snapshot();
                (res, fallback_snap)
            },
            move |this, (res, fallback_snap), cx| {
                let current = this.apps_session_current(start_gen, cx);
                this.update_apps_ui(cx, |st| {
                    let ok = st.slot_mut(Slot::McpAction).finish(my_seq);
                    if !current || !ok {
                        return;
                    }
                    match res {
                        Ok((snap, notice)) => {
                            st.external_mcp = snap;
                            if let Some((tone, msg)) = notice {
                                st.set_notice(tone, msg);
                            }
                        }
                        Err(err) => {
                            st.external_mcp = fallback_snap;
                            st.set_notice(NoticeTone::SecurityOrange, err);
                        }
                    }
                });
            },
        );
    }

    fn open_mcp_setup_from_template(
        &mut self,
        tpl: PopularMcpTemplate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let existing = self
            .apps_ui(cx)
            .and_then(|st| st.external_mcp.servers.iter().find(|s| s.id == tpl.id))
            .cloned();
        let draft = if let Some(srv) = existing {
            build_setup_draft(
                SetupDraftSeed {
                    is_edit: true,
                    title: format!("Edit {}", srv.name),
                    provider: srv.provider,
                    description: srv.description,
                    setup_hint: Some(tpl.setup_hint),
                    id_val: srv.id,
                    name_val: srv.name,
                    transport: &srv.transport,
                    policy: srv.policy,
                    mask_pii: srv.mask_pii,
                },
                window,
                cx,
            )
        } else {
            build_setup_draft(
                SetupDraftSeed {
                    is_edit: false,
                    title: format!("Set up {}", tpl.name),
                    provider: tpl.provider,
                    description: tpl.description,
                    setup_hint: Some(tpl.setup_hint),
                    id_val: tpl.id,
                    name_val: tpl.name,
                    transport: &tpl.transport,
                    policy: tpl.default_policy,
                    mask_pii: true,
                },
                window,
                cx,
            )
        };
        self.update_apps_ui(cx, |st| {
            st.mcp_config_server_id = None;
            st.mcp_import_open = false;
            st.mcp_setup_draft = Some(draft);
        });
    }

    fn open_mcp_setup_custom(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let transport = ExternalMcpTransport::Stdio {
            command: String::new(),
            args: Vec::new(),
            env_keys: Vec::new(),
        };
        let draft = build_setup_draft(
            SetupDraftSeed {
                is_edit: false,
                title: "Add custom MCP server".into(),
                provider: "Custom".into(),
                description: String::new(),
                setup_hint: None,
                id_val: String::new(),
                name_val: String::new(),
                transport: &transport,
                policy: ExternalMcpPolicyMode::ReadOnly,
                mask_pii: true,
            },
            window,
            cx,
        );
        self.update_apps_ui(cx, |st| {
            st.mcp_config_server_id = None;
            st.mcp_import_open = false;
            st.mcp_setup_draft = Some(draft);
        });
    }

    fn open_mcp_setup_edit(
        &mut self,
        srv: &ExternalMcpServerView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = build_setup_draft(
            SetupDraftSeed {
                is_edit: true,
                title: format!("Edit {}", srv.name),
                provider: srv.provider.clone(),
                description: srv.description.clone(),
                setup_hint: None,
                id_val: srv.id.clone(),
                name_val: srv.name.clone(),
                transport: &srv.transport,
                policy: srv.policy,
                mask_pii: srv.mask_pii,
            },
            window,
            cx,
        );
        self.update_apps_ui(cx, |st| {
            st.mcp_config_server_id = None;
            st.mcp_import_open = false;
            st.mcp_setup_draft = Some(draft);
        });
    }

    fn open_mcp_import_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let textarea = cx.new(|cx| {
            TextareaState::new(window, cx)
                .soft_wrap(true)
                .rows(7)
                .placeholder(MCP_JSON_PLACEHOLDER)
        });
        self.update_apps_ui(cx, |st| {
            st.mcp_config_server_id = None;
            st.mcp_setup_draft = None;
            st.mcp_import_textarea = Some(textarea);
            st.mcp_import_open = true;
        });
    }

    fn submit_mcp_setup_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.apps_ui(cx).and_then(|st| st.mcp_setup_draft.clone()) else {
            return;
        };
        let raw_name = draft.name_input.read(cx).value().trim().to_owned();
        let raw_id = draft.id_input.read(cx).value().trim().to_owned();
        let cmd_or_url = draft.cmd_or_url_input.read(cx).value().trim().to_owned();
        let raw_args = draft.args_input.read(cx).value().trim().to_owned();
        let sec_key = draft.secret_key_input.read(cx).value().trim().to_owned();
        let sec_val = draft.secret_val_input.read(cx).value().trim().to_owned();

        let id_source = if raw_id.is_empty() {
            &raw_name
        } else {
            &raw_id
        };
        let id = match sanitize_server_id(id_source) {
            Ok(slug) => slug,
            Err(err) => {
                return self.update_apps_ui(cx, |st| {
                    st.set_notice(NoticeTone::SecurityOrange, err.to_string());
                });
            }
        };
        let name = if raw_name.is_empty() {
            id.clone()
        } else {
            raw_name
        };
        let mut env_secrets = BTreeMap::new();
        let mut header_secrets = BTreeMap::new();
        let transport = if draft.is_http {
            let mut header_keys = Vec::new();
            if !sec_key.is_empty() && !sec_val.is_empty() {
                header_keys.push(sec_key.clone());
                header_secrets.insert(sec_key, sec_val);
            }
            ExternalMcpTransport::StreamableHttp {
                url: cmd_or_url,
                header_keys,
            }
        } else {
            let args: Vec<String> = raw_args.split_whitespace().map(str::to_owned).collect();
            let mut env_keys = Vec::new();
            if !sec_key.is_empty() && !sec_val.is_empty() {
                env_keys.push(sec_key.clone());
                env_secrets.insert(sec_key, sec_val);
            }
            ExternalMcpTransport::Stdio {
                command: cmd_or_url,
                args,
                env_keys,
            }
        };
        let requires_network = transport.is_remote_endpoint();
        let req = ExternalMcpUpsertRequest {
            id: id.clone(),
            name: name.clone(),
            provider: if draft.provider.is_empty() {
                "Custom".into()
            } else {
                draft.provider
            },
            description: draft.description,
            transport,
            enabled: true,
            requires_network,
            policy: draft.policy,
            mask_pii: draft.mask_pii,
            env_secrets,
            header_secrets,
        };
        // Clear secret field immediately before closing modal.
        draft
            .secret_val_input
            .update(cx, |inp, cx| inp.set_value("", window, cx));
        self.update_apps_ui(cx, |st| st.mcp_setup_draft = None);
        self.dispatch_mcp_action(
            move |svc| {
                let snap = svc
                    .external_mcp_add_or_update(req)
                    .map_err(|e| e.to_string())?;
                match svc.external_mcp_refresh_tools(&id) {
                    Ok(live) => {
                        let count = live
                            .servers
                            .iter()
                            .find(|s| s.id == id)
                            .map_or(0, |s| s.tool_count);
                        Ok((
                            live,
                            Some((
                                NoticeTone::LiveGreen,
                                format!(
                                    "Saved & connected {name} ({} ready).",
                                    Format::plural(count, "tool", "tools")
                                ),
                            )),
                        ))
                    }
                    Err(err) => Ok((
                        svc.external_mcp_snapshot(),
                        Some((
                            NoticeTone::InfoBlue,
                            format!(
                                "Saved {name} ({} configured). Connect note: {err}",
                                snap.servers.len()
                            ),
                        )),
                    )),
                }
            },
            cx,
        );
    }

    fn submit_mcp_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(textarea) = self
            .apps_ui(cx)
            .and_then(|st| st.mcp_import_textarea.clone())
        else {
            return;
        };
        let raw = textarea.read(cx).value().to_string();
        textarea.update(cx, |ta, cx| ta.set_value("", window, cx));
        self.update_apps_ui(cx, |st| {
            st.mcp_import_open = false;
            st.mcp_import_textarea = None;
        });
        self.dispatch_mcp_action(
            move |svc| {
                let (count, snap) = svc
                    .external_mcp_import_mcp_json(&raw)
                    .map_err(|e| e.to_string())?;
                Ok((
                    snap,
                    Some((
                        NoticeTone::LiveGreen,
                        format!(
                            "Imported {} from mcp.json (Read-Only default, secrets sealed).",
                            Format::plural(count, "MCP server", "MCP servers")
                        ),
                    )),
                ))
            },
            cx,
        );
    }

    pub(super) fn render_mcp_hub_tab(
        &self,
        ui: &AppsUiState,
        stamp: AppsPostureStamp,
        apps_paused: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let snap = &ui.external_mcp;
        let busy = ui.slot(Slot::McpAction).busy;
        let locked = stamp.locked;
        let catalog = if snap.catalog.is_empty() {
            cloak_core::external_mcp::popular_mcp_catalog()
        } else {
            snap.catalog.clone()
        };

        let posture_banner = if locked {
            Some(
                PostureBanner::new(NoticeTone::SecurityOrange, "Cloak is locked")
                    .body("Unlock Cloak to connect, configure, or call external MCP servers.")
                    .render(cx),
            )
        } else if apps_paused {
            Some(
                PostureBanner::new(NoticeTone::SecurityOrange, "Connected Apps paused")
                    .body("External MCP tool execution is paused until you resume Connected Apps.")
                    .render(cx),
            )
        } else if stamp.offline || stamp.effective_profile == SecurityProfile::LocalOnly {
            Some(
                PostureBanner::new(NoticeTone::Neutral, "Local-only posture active")
                    .body(
                        "Local stdio MCP servers (such as Zotero, Obsidian, and Filesystem) \
                         stay available; remote HTTPS servers are blocked.",
                    )
                    .render(cx),
            )
        } else {
            None
        };

        let configured_server = ui
            .mcp_config_server_id
            .as_deref()
            .and_then(|id| snap.servers.iter().find(|s| s.id == id));

        UiSurface::v_scroll("apps-mcp-hub-scroll")
            .child(PageHeader::new("External MCP Hub").compact().maybe_subtitle(Some(
                    "Connect local or remote MCP servers behind Cloak's automatic secret blocking, PII masking, and per-tool policies."
                        .into(),
                )).maybe_right(Some(
                    Btn::of(
                        "mcp-hub-refresh-all",
                        Format::pick(busy, "Working…", "Refresh All"),
                        Btn::Ghost,
                        locked || busy,
                        cx.listener(|this, _, _, cx| {
                            this.dispatch_mcp_action(
                                |svc| {
                                    let snap = svc.external_mcp_snapshot();
                                    let mut refreshed = 0usize;
                                    for srv in &snap.servers {
                                        if srv.enabled
                                            && srv.blocked_reason.is_none()
                                            && svc.external_mcp_refresh_tools(&srv.id).is_ok()
                                        {
                                            refreshed += 1;
                                        }
                                    }
                                    Ok((
                                        svc.external_mcp_snapshot(),
                                        Some((
                                            NoticeTone::InfoBlue,
                                            format!(
                                                "Refreshed {}.",
                                                Format::plural(refreshed, "active MCP server", "active MCP servers")
                                            ),
                                        )),
                                    ))
                                },
                                cx,
                            );
                        }),
                    )
                    .into_any_element(),
                )).render(cx))
            .when_some(posture_banner, |el, b| el.child(b))
            .when_some(snap.store_error.clone(), |el, err| {
                el.child(PostureBanner::new(NoticeTone::SecurityOrange, "External MCP config warning").body(err).render(cx))
            })
            .when_some(ui.mcp_setup_draft.as_ref(), |el, draft| {
                el.child(self.render_mcp_setup_modal(draft, busy, window, cx))
            })
            .when(ui.mcp_import_open, |el| {
                el.child(self.render_mcp_import_modal(ui, busy, window, cx))
            })
            .when_some(configured_server, |el, srv| {
                el.child(self.render_mcp_config_sheet(srv, locked, busy, window, cx))
            })
            .child(self.render_connected_servers_section(snap, locked, busy, cx))
            .child(self.render_popular_mcps_section(snap, &catalog, stamp.service_generation, locked, cx))
            .child(self.render_manual_setup_bar(locked, cx))
    }

    fn render_connected_servers_section(
        &self,
        snap: &ExternalMcpSnapshot,
        locked: bool,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let schema_note = if snap.estimated_schema_tokens > 0 {
            format!(" · ~{} schema tokens", snap.estimated_schema_tokens)
        } else {
            String::new()
        };
        let heading = UiSurface::section_header(
            format!("Connected MCP Servers ({})", snap.servers.len()),
            Some(
                (format!(
                    "{} ready across {} enabled{} · {} redactions applied",
                    Format::plural(snap.ready_tool_count, "tool", "tools"),
                    snap.enabled_server_count,
                    schema_note,
                    snap.total_redactions
                ))
                .into(),
            ),
            cx,
        );
        if snap.servers.is_empty() {
            return UiSurface::col().child(heading).child(EmptyState::quiet_group(
                "mcp-hub-connected-empty",
                "No external MCP servers configured yet. Choose one from Popular MCPs below or add a custom server.",
                cx,
            ));
        }

        let rows: Vec<AnyElement> = snap
            .servers
            .iter()
            .map(|srv| {
                let (tone, status_text) = server_status_summary(srv);
                let sid_refresh = srv.id.clone();
                let sid_cfg = srv.id.clone();
                let sid_toggle = srv.id.clone();
                let sname_refresh = srv.name.clone();
                let icon_box = div()
                    .size(px(28.))
                    .flex_shrink_0()
                    .rounded(px(7.))
                    .bg(cx.theme().foreground.opacity(0.06))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(BrandMark::icon(
                        icon_for_server(&srv.id, srv.requires_network),
                        14.,
                    ));
                let meta_line = if srv.total_calls > 0 || srv.redactions_applied > 0 {
                    Some(format!(
                        "{} · {} · {} redactions",
                        srv.policy.label(),
                        Format::plural(srv.total_calls as usize, "call", "calls"),
                        srv.redactions_applied
                    ))
                } else {
                    Some(format!(
                        "{} · {}",
                        srv.policy.label(),
                        Format::end_truncate(&srv.transport_label, 52)
                    ))
                };

                h_flex()
                    .id(format!("mcp-server-row-{}", srv.id))
                    .w_full()
                    .min_w_0()
                    .px_3()
                    .py_2p5()
                    .gap_2p5()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w(px(180.))
                            .gap_2p5()
                            .items_center()
                            .child(icon_box)
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_medium()
                                            .truncate()
                                            .child(srv.name.clone()),
                                    )
                                    .child(
                                        h_flex()
                                            .min_w_0()
                                            .items_center()
                                            .gap_1p5()
                                            .child(StatusPill::dot(tone, 7., cx))
                                            .child(
                                                UiSurface::quiet(status_text, cx)
                                                    .min_w_0()
                                                    .truncate(),
                                            ),
                                    )
                                    .when_some(meta_line, |c, m| {
                                        c.child(UiSurface::quiet(m, cx).min_w_0().truncate())
                                    }),
                            ),
                    )
                    .child(
                        UiSurface::row_wrap()
                            .flex_shrink_0()
                            .child(Btn::of(
                                format!("mcp-refresh-{}", srv.id),
                                "Refresh",
                                Btn::Ghost,
                                locked || busy || !srv.enabled || srv.blocked_reason.is_some(),
                                cx.listener(move |this, _, _, cx| {
                                    let id = sid_refresh.clone();
                                    let name = sname_refresh.clone();
                                    this.dispatch_mcp_action(
                                        move |svc| {
                                            let snap = svc
                                                .external_mcp_refresh_tools(&id)
                                                .map_err(|e| e.to_string())?;
                                            let tools = snap
                                                .servers
                                                .iter()
                                                .find(|s| s.id == id)
                                                .map_or(0, |s| s.tool_count);
                                            Ok((
                                                snap,
                                                Some((
                                                    NoticeTone::LiveGreen,
                                                    format!(
                                                        "Connected to {name} ({} ready).",
                                                        Format::plural(tools, "tool", "tools")
                                                    ),
                                                )),
                                            ))
                                        },
                                        cx,
                                    );
                                }),
                            ))
                            .child(Btn::of(
                                format!("mcp-configure-{}", srv.id),
                                "Configure",
                                Btn::Ghost,
                                locked,
                                cx.listener(move |this, _, _, cx| {
                                    let id = sid_cfg.clone();
                                    this.update_apps_ui(cx, |st| {
                                        st.mcp_setup_draft = None;
                                        st.mcp_import_open = false;
                                        st.mcp_config_server_id =
                                            if st.mcp_config_server_id.as_deref() == Some(&id) {
                                                None
                                            } else {
                                                Some(id)
                                            };
                                    });
                                }),
                            ))
                            .child(
                                Switch::new(format!("mcp-toggle-{}", srv.id))
                                    .checked(srv.enabled)
                                    .disabled(locked || busy)
                                    .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                                        let id = sid_toggle.clone();
                                        let next = *checked;
                                        this.dispatch_mcp_action(
                                            move |svc| {
                                                let snap = svc
                                                    .external_mcp_set_enabled(&id, next)
                                                    .map_err(|e| e.to_string())?;
                                                Ok((snap, None))
                                            },
                                            cx,
                                        );
                                    })),
                            ),
                    )
                    .into_any_element()
            })
            .collect();

        UiSurface::col().child(heading).child(UiSurface::group_rows(
            "mcp-hub-connected-servers",
            rows,
            cx,
        ))
    }

    fn render_mcp_config_sheet(
        &self,
        srv: &ExternalMcpServerView,
        locked: bool,
        busy: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let sid_pol = srv.id.clone();
        let sid_ref = srv.id.clone();
        let sid_rm = srv.id.clone();
        let sname_rm = srv.name.clone();
        let srv_edit = srv.clone();

        let tools_view: AnyElement = if srv.tools.is_empty() {
            UiSurface::quiet(
                "No tools discovered yet. Click Refresh Tools to inspect this server's catalog.",
                cx,
            )
            .into_any_element()
        } else {
            let mut list = UiSurface::group_box("mcp-config-tools-group", cx);
            for (idx, tool) in srv.tools.iter().enumerate() {
                if idx > 0 {
                    list = list.child(UiSurface::divider(cx));
                }
                let sid_t = srv.id.clone();
                let tname = tool.name.clone();
                let title = if tool.likely_mutating {
                    format!("{} · Write", tool.name)
                } else {
                    tool.name.clone()
                };
                let subtitle = if tool.description.is_empty() {
                    format!("Exposed as {}", tool.namespaced_name)
                } else {
                    tool.description.clone()
                };
                list = list.child(Row::switch(
                    title,
                    subtitle,
                    (
                        format!("mcp-tool-toggle-{}-{}", srv.id, tool.name),
                        tool.enabled,
                        locked || busy,
                    ),
                    cx.listener(move |this, checked: &bool, _, cx| {
                        let sid = sid_t.clone();
                        let tn = tname.clone();
                        let next = *checked;
                        this.dispatch_mcp_action(
                            move |svc| {
                                let snap = svc
                                    .external_mcp_set_tool_enabled(&sid, &tn, next)
                                    .map_err(|e| e.to_string())?;
                                Ok((snap, None))
                            },
                            cx,
                        );
                    }),
                    cx,
                ));
            }
            ConfirmSheet::clamped_scroll("mcp-config-tools-scroll", window)
                .child(list)
                .into_any_element()
        };

        ConfirmSheet::modal(
            "mcp-hub-config-sheet",
            format!("Configure {}", srv.name),
            Some(srv.transport_label.clone().into()),
            "mcp-config-close",
            cx.listener(|this, _, _, cx| {
                this.update_apps_ui(cx, |st| st.mcp_config_server_id = None);
            }),
            cx,
        )
        .child(
            v_flex()
                .gap_1()
                .child(UiSurface::heading_xs("Approval Policy"))
                .child(SectionTabs::view_choices(
                    "mcp-policy-choice",
                    POLICY_CHOICES,
                    srv.policy,
                    move |this, next_policy, cx| {
                        let sid = sid_pol.clone();
                        this.dispatch_mcp_action(
                            move |svc| {
                                let snap = svc
                                    .external_mcp_set_policy(&sid, next_policy)
                                    .map_err(|e| e.to_string())?;
                                Ok((
                                    snap,
                                    Some((
                                        NoticeTone::InfoBlue,
                                        format!("Policy updated to {}.", next_policy.label()),
                                    )),
                                ))
                            },
                            cx,
                        );
                    },
                    cx,
                ))
                .child(UiSurface::quiet(srv.policy.short_note(), cx)),
        )
        .child(
            h_flex()
                .gap_1p5()
                .items_center()
                .child(BrandMark::icon(LucideIcon::ShieldCheck, 13.))
                .child(UiSurface::quiet(
                    format!(
                        "Cloak MCP Firewall active · {} · {} redactions applied",
                        Format::plural(srv.total_calls as usize, "call", "calls"),
                        srv.redactions_applied
                    ),
                    cx,
                )),
        )
        .child(UiSurface::heading_xs(format!(
            "Tools ({} of {} enabled)",
            srv.enabled_tool_count, srv.tool_count
        )))
        .child(tools_view)
        .child(
            UiSurface::bar()
                .justify_between()
                .child(Btn::pair(
                    Btn::of(
                        "mcp-config-refresh",
                        "Refresh Tools",
                        Btn::Primary,
                        locked || busy || !srv.enabled || srv.blocked_reason.is_some(),
                        cx.listener(move |this, _, _, cx| {
                            let id = sid_ref.clone();
                            this.dispatch_mcp_action(
                                move |svc| {
                                    let snap = svc
                                        .external_mcp_refresh_tools(&id)
                                        .map_err(|e| e.to_string())?;
                                    Ok((
                                        snap,
                                        Some((NoticeTone::LiveGreen, "Tools refreshed.".into())),
                                    ))
                                },
                                cx,
                            );
                        }),
                    ),
                    Btn::of(
                        "mcp-config-edit",
                        "Edit Connection",
                        Btn::Ghost,
                        locked || busy,
                        cx.listener(move |this, _, window, cx| {
                            this.open_mcp_setup_edit(&srv_edit, window, cx);
                        }),
                    ),
                ))
                .child(Btn::of(
                    "mcp-config-remove",
                    "Remove Server",
                    Btn::Danger,
                    locked || busy,
                    cx.listener(move |this, _, _, cx| {
                        let id = sid_rm.clone();
                        let name = sname_rm.clone();
                        this.update_apps_ui(cx, |st| st.mcp_config_server_id = None);
                        this.dispatch_mcp_action(
                            move |svc| {
                                let snap =
                                    svc.external_mcp_remove(&id).map_err(|e| e.to_string())?;
                                Ok((
                                    snap,
                                    Some((NoticeTone::Neutral, format!("Removed {name}."))),
                                ))
                            },
                            cx,
                        );
                    }),
                )),
        )
    }

    fn render_popular_mcps_section(
        &self,
        snap: &ExternalMcpSnapshot,
        catalog: &[PopularMcpTemplate],
        generation: u64,
        locked: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let cards: Vec<(String, Stateful<Div>)> = catalog
            .iter()
            .map(|tpl| {
                let configured = snap.servers.iter().any(|s| s.id == tpl.id);
                let tpl_click = tpl.clone();
                let scope_note = Format::pick(tpl.requires_network, "HTTPS", "Local");
                let haystack =
                    format!("{} {} {} {}", tpl.id, tpl.name, tpl.description, scope_note);
                let card = UiSurface::card(format!("mcp-popular-card-{}", tpl.id), cx)
                    .justify_between()
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                h_flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap_1p5()
                                            .min_w_0()
                                            .child(BrandMark::icon(
                                                icon_for_server(&tpl.id, tpl.requires_network),
                                                14.,
                                            ))
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_semibold()
                                                    .truncate()
                                                    .child(tpl.name.clone()),
                                            ),
                                    )
                                    .child(UiSurface::quiet(scope_note, cx)),
                            )
                            .child(UiSurface::quiet(tpl.description.clone(), cx)),
                    )
                    .child(h_flex().pt_1().justify_end().child(Btn::of(
                        format!("mcp-popular-setup-{}", tpl.id),
                        Format::pick(configured, "Edit", "Set Up"),
                        if configured { Btn::Ghost } else { Btn::Primary },
                        locked,
                        cx.listener(move |this, _, window, cx| {
                            this.open_mcp_setup_from_template(tpl_click.clone(), window, cx);
                        }),
                    )));
                (haystack, card)
            })
            .collect();

        CatalogWorkbench::new(
            [
                "mcp-popular-filter",
                "mcp-hub-popular-grid",
                "mcp-popular-empty",
                "mcp-popular-clear",
            ],
            [
                "Filter MCP templates",
                "Clear search",
                "No matching MCP templates",
                "Try a different name or clear the search filter.",
            ],
            generation,
            (210., 360., 10.),
            cards,
        )
        .heading("Popular MCPs", Some(catalog.len()))
        .trailing("1-click Read-Only templates behind Cloak's secret & PII firewall.")
    }

    fn render_manual_setup_bar(&self, locked: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        UiSurface::card("mcp-hub-manual-bar", cx).child(
            UiSurface::bar()
                .justify_between()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(px(180.))
                        .gap_0p5()
                        .child(UiSurface::heading_xs("Manual MCP server setup"))
                        .child(UiSurface::quiet(
                            "Add any local stdio command, remote HTTPS endpoint, or import a standard mcp.json.",
                            cx,
                        )),
                )
                .child(Btn::pair(
                    Btn::of(
                        "mcp-hub-add-custom",
                        "+ Add custom MCP",
                        Btn::Primary,
                        locked,
                        cx.listener(|this, _, window, cx| {
                            this.open_mcp_setup_custom(window, cx);
                        }),
                    ),
                    Btn::of(
                        "mcp-hub-import-json",
                        "Import mcp.json",
                        Btn::Ghost,
                        locked,
                        cx.listener(|this, _, window, cx| {
                            this.open_mcp_import_sheet(window, cx);
                        }),
                    ),
                )),
        )
    }

    fn render_mcp_setup_modal(
        &self,
        draft: &McpSetupDraft,
        busy: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mut form = v_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .when_some(draft.setup_hint.clone(), |el, hint| {
                el.child(
                    PostureBanner::new(NoticeTone::InfoBlue, "Setup hint")
                        .body(hint)
                        .render(cx),
                )
            })
            .child(
                v_flex()
                    .gap_1()
                    .child(UiSurface::quiet("Transport", cx))
                    .child(SectionTabs::view_choices(
                        "mcp-setup-transport",
                        TRANSPORT_CHOICES,
                        draft.is_http,
                        |this, is_http, cx| {
                            this.update_apps_ui(cx, |st| {
                                if let Some(d) = st.mcp_setup_draft.as_mut() {
                                    d.is_http = is_http;
                                }
                            });
                        },
                        cx,
                    )),
            )
            .child(input_field_row(
                "Display Name",
                "mcp-setup-name",
                &draft.name_input,
                cx,
            ))
            .child(input_field_row(
                "Server ID (slug)",
                "mcp-setup-id",
                &draft.id_input,
                cx,
            ))
            .child(input_field_row(
                Format::pick(draft.is_http, "HTTPS Server URL", "Command"),
                "mcp-setup-cmd-or-url",
                &draft.cmd_or_url_input,
                cx,
            ));

        if !draft.is_http {
            form = form.child(input_field_row(
                "Arguments (space-separated)",
                "mcp-setup-args",
                &draft.args_input,
                cx,
            ));
        }

        form = form
            .child(input_field_row(
                Format::pick(
                    draft.is_http,
                    "Header Name (e.g. Authorization)",
                    "Env Variable Name (optional)",
                ),
                "mcp-setup-secret-key",
                &draft.secret_key_input,
                cx,
            ))
            .child(input_field_row(
                "Secret Value (encrypted in Cloak vault, never logged)",
                "mcp-setup-secret-val",
                &draft.secret_val_input,
                cx,
            ))
            .child(
                v_flex()
                    .gap_1()
                    .child(UiSurface::quiet("Approval Policy", cx))
                    .child(SectionTabs::view_choices(
                        "mcp-setup-policy",
                        POLICY_CHOICES,
                        draft.policy,
                        |this, pol, cx| {
                            this.update_apps_ui(cx, |st| {
                                if let Some(d) = st.mcp_setup_draft.as_mut() {
                                    d.policy = pol;
                                }
                            });
                        },
                        cx,
                    )),
            );

        ConfirmSheet::modal(
            "mcp-hub-setup-modal",
            draft.title.clone(),
            Some("Configured behind Cloak's automatic secret blocking & PII firewall.".into()),
            "mcp-setup-close",
            cx.listener(|this, _, window, cx| {
                if let Some(d) = this.apps_ui(cx).and_then(|st| st.mcp_setup_draft.clone()) {
                    d.secret_val_input
                        .update(cx, |inp, cx| inp.set_value("", window, cx));
                }
                this.update_apps_ui(cx, |st| st.mcp_setup_draft = None);
            }),
            cx,
        )
        .child(ConfirmSheet::clamped_scroll("mcp-setup-scroll", window).child(form))
        .child(Btn::pair(
            Btn::of(
                "mcp-setup-save",
                Format::pick(draft.is_edit, "Save Changes", "Save & Connect"),
                Btn::Primary,
                busy,
                cx.listener(|this, _, window, cx| this.submit_mcp_setup_draft(window, cx)),
            ),
            Btn::act(
                "mcp-setup-cancel",
                "Cancel",
                Btn::Ghost,
                cx.listener(|this, _, window, cx| {
                    if let Some(d) = this.apps_ui(cx).and_then(|st| st.mcp_setup_draft.clone()) {
                        d.secret_val_input
                            .update(cx, |inp, cx| inp.set_value("", window, cx));
                    }
                    this.update_apps_ui(cx, |st| st.mcp_setup_draft = None);
                }),
            ),
        ))
    }

    fn render_mcp_import_modal(
        &self,
        ui: &AppsUiState,
        busy: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let editor = ui.mcp_import_textarea.as_ref().map(|ta| {
            div()
                .id("mcp-import-textarea")
                .w_full()
                .child(Textarea::new(ta).w_full().h(px(160.)))
        });
        ConfirmSheet::modal(
            "mcp-hub-import-modal",
            "Import mcp.json",
            Some(
                "Paste a standard {\"mcpServers\": { ... }} JSON block. Secrets are sealed automatically."
                    .into(),
            ),
            "mcp-import-close",
            cx.listener(|this, _, window, cx| {
                if let Some(ta) = this
                    .apps_ui(cx)
                    .and_then(|st| st.mcp_import_textarea.clone())
                {
                    ta.update(cx, |t, cx| t.set_value("", window, cx));
                }
                this.update_apps_ui(cx, |st| {
                    st.mcp_import_open = false;
                    st.mcp_import_textarea = None;
                });
            }),
            cx,
        )
        .child(
            ConfirmSheet::clamped_scroll("mcp-import-scroll", window)
                .gap_2()
                .when_some(editor, |el, ta| el.child(ta))
                .child(UiSurface::quiet(
                    "Imported servers default to Read-Only and route remote HTTPS endpoints through Cloak's Tor/offline posture gates.",
                    cx,
                )),
        )
        .child(Btn::pair(
            Btn::of(
                "mcp-import-submit",
                "Import Servers",
                Btn::Primary,
                busy,
                cx.listener(|this, _, window, cx| this.submit_mcp_import(window, cx)),
            ),
            Btn::act(
                "mcp-import-cancel",
                "Cancel",
                Btn::Ghost,
                cx.listener(|this, _, window, cx| {
                    if let Some(ta) = this
                        .apps_ui(cx)
                        .and_then(|st| st.mcp_import_textarea.clone())
                    {
                        ta.update(cx, |t, cx| t.set_value("", window, cx));
                    }
                    this.update_apps_ui(cx, |st| {
                        st.mcp_import_open = false;
                        st.mcp_import_textarea = None;
                    });
                }),
            ),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{AppsUiState, server_status_summary};
    use crate::workspace::WorkspaceWindow;
    use cloak_core::external_mcp::{ExternalMcpPolicyMode, ExternalMcpTransport};
    use cloak_desktop_service::{DesktopService, ExternalMcpServerView};

    use tempfile::TempDir;

    fn sample_server(enabled: bool, connected: bool) -> ExternalMcpServerView {
        ExternalMcpServerView {
            id: "zotero".into(),
            name: "Zotero".into(),
            provider: "Zotero".into(),
            description: "Local library".into(),
            transport_label: "stdio · uvx zotero-mcp".into(),
            transport: ExternalMcpTransport::Stdio {
                command: "uvx".into(),
                args: vec!["zotero-mcp".into()],
                env_keys: Vec::new(),
            },
            connected,
            tool_count: 38,
            enabled_tool_count: 38,
            tools: Vec::new(),
            enabled,
            policy: ExternalMcpPolicyMode::ReadOnly,
            mask_pii: true,
            requires_network: false,
            blocked_reason: None,
            last_error: None,
            total_calls: 0,
            redactions_applied: 0,
        }
    }

    #[test]
    fn server_status_summary_reports_connected_disabled_and_posture_block() {
        let (tone, msg) = server_status_summary(&sample_server(true, true));
        assert_eq!(tone, NoticeTone::LiveGreen);
        assert_eq!(msg, "Connected · 38 tools ready");

        let (tone_off, msg_off) = server_status_summary(&sample_server(false, false));
        assert_eq!(tone_off, NoticeTone::Neutral);
        assert!(msg_off.contains("Disabled"));

        let mut blocked = sample_server(true, false);
        blocked.blocked_reason =
            Some("Connections are set to Local only — remote MCP servers are blocked.".into());
        let (tone_blk, msg_blk) = server_status_summary(&blocked);
        assert_eq!(tone_blk, NoticeTone::SecurityOrange);
        assert!(msg_blk.contains("Local only"));
    }

    #[test]
    fn apps_sub_route_routes_mcp_hub_and_preserves_permissions_mcp_alias() {
        let mut st = AppsUiState::default();
        st.apply_sub_route(Some("mcp-hub"), None);
        assert_eq!(st.active_tab, super::super::state::AppsSubTab::McpHub);
        st.apply_sub_route(Some("mcp"), None);
        assert_eq!(st.active_tab, super::super::state::AppsSubTab::Permissions);
    }

    #[gpui_kit::test]
    fn mcp_hub_renders_popular_gallery_and_wipes_modal_secrets_on_lock(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::state::CloakSphere;
        use gpui_kit::base::Root;
        use gpui_kit::test::TestWindowExt as _;
        use gpui_kit::{AppContext as _, Entity, VisualTestContext, Window};

        let dir = TempDir::new().unwrap();
        let service = DesktopService::open_production(dir.path(), None).unwrap();
        cx.update(gpui_kit::init);
        let mut view_holder: Option<Entity<WorkspaceWindow>> = None;
        let window = cx.add_window(|window: &mut Window, cx| {
            let view =
                cx.new(|cx| WorkspaceWindow::new(service.clone(), "mcp-hub-test", window, cx));
            view_holder = Some(view.clone());
            Root::new(view, window, cx)
        });
        let view = view_holder.expect("view initialized");
        let mut vcx = VisualTestContext::from_window(window.into(), cx);
        vcx.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.select_sphere(CloakSphere::Apps, window, cx);
                v.select_apps_tab(super::super::state::AppsSubTab::McpHub, window, cx);
            });
            window.render_frame(cx);
            assert!(window.find("apps-tab-mcp-hub").visible());
            assert!(window.find("mcp-popular-setup-zotero").visible());
            assert!(window.find("mcp-popular-setup-obsidian").visible());
            assert!(window.find("mcp-popular-setup-github").visible());
            assert!(window.find("mcp-hub-add-custom").visible());
            assert!(window.find("mcp-hub-import-json").visible());

            // Open custom setup modal and verify lock wipe closes modal & clears state cleanly.
            view.update(cx, |v, cx| v.open_mcp_setup_custom(window, cx));
            window.render_frame(cx);
            assert!(window.find("mcp-setup-save").visible());
            assert!(window.find("mcp-setup-cancel").visible());

            view.update(cx, |v, cx| {
                v.update_apps_ui(cx, |st| {
                    let _ = st.wipe_sensitive_state();
                });
            });
            window.render_frame(cx);
            assert!(window.try_find("mcp-setup-save").is_none());
        });
    }
}
