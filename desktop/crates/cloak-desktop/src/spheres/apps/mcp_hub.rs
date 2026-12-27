//! Connected Apps -> External MCP Hub: connected servers, Popular MCPs catalog, and manual setup.

mod import;

use std::collections::{BTreeMap, BTreeSet};

use super::state::{AppsPostureStamp, AppsUiState, Slot};
use crate::integration_shell::spawn_bg_apply;
use crate::workspace::WorkspaceWindow;
use cloak_core::external_mcp::{
    ExternalMcpPolicyMode, ExternalMcpTransport, PopularMcpTemplate, sanitize_server_id,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::{
    DesktopService, ExternalMcpServerView, ExternalMcpSnapshot, ExternalMcpUpsertRequest,
    ServiceError,
};
use cloak_ui_kit::{
    ActionBar, BrandMark, Btn, CatalogWorkbench, ConfirmSheet, EmptyState, FormPageBuilder, Format,
    InputCap, LucideIcon, NoticeTone, PageHeader, PostureBanner, Row, SectionTabs, StatusPill,
    UiSurface,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, h_flex, input::InputState, switch::Switch, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

const POLICIES: &[(ExternalMcpPolicyMode, &str)] = &[
    (ExternalMcpPolicyMode::ReadOnly, "Read-Only"),
    (ExternalMcpPolicyMode::AskEachTime, "Ask Each Time"),
    (ExternalMcpPolicyMode::AutoAllow, "Auto-Allow"),
];
const TRANSPORTS: &[(bool, &str)] = &[(false, "Local Stdio"), (true, "Remote HTTPS")];
const CAPS: [usize; 6] = [
    48,
    InputCap::NAME,
    InputCap::PATH,
    InputCap::PATH,
    InputCap::NAME,
    InputCap::PATH,
];

type McpBgResult = Result<(ExternalMcpSnapshot, Option<(NoticeTone, String)>), String>;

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
    pub fields: [Entity<InputState>; 6],
    // The command/URL, credential name and masked value belong to one transport.
    other_transport: [Entity<InputState>; 3],
}

fn server_icon(id: &str, net: bool) -> LucideIcon {
    match id {
        "zotero" => LucideIcon::Library,
        "obsidian" => LucideIcon::FileLock,
        "filesystem" => LucideIcon::Folder,
        "github" => LucideIcon::GitBranch,
        "linear" | "notion" | "figma" => LucideIcon::LayoutGrid,
        "sentry" => LucideIcon::Activity,
        "atlassian" => LucideIcon::Compass,
        _ if net => LucideIcon::Globe,
        _ => LucideIcon::Plug,
    }
}

fn server_status_summary(s: &ExternalMcpServerView) -> (NoticeTone, String) {
    if let Some(r) = &s.blocked_reason {
        return (NoticeTone::SecurityOrange, r.clone());
    }
    if !s.enabled {
        return (NoticeTone::Neutral, "Disabled · 0 tools active".into());
    }
    if s.connected {
        let lbl = if s.tool_count == s.enabled_tool_count {
            format!(
                "Connected · {} ready",
                Format::plural(s.enabled_tool_count, "tool", "tools")
            )
        } else {
            format!(
                "Connected · {} of {} tools ready",
                s.enabled_tool_count, s.tool_count
            )
        };
        return (NoticeTone::LiveGreen, lbl);
    }
    if let Some(e) = &s.last_error {
        return (NoticeTone::SecurityOrange, format!("Not connected · {e}"));
    }
    let msg = if s.tool_count > 0 {
        format!(
            "Idle · {} cached — click Refresh to connect",
            Format::plural(s.tool_count, "tool", "tools")
        )
    } else {
        "Configured · click Refresh to connect and list tools".into()
    };
    (NoticeTone::Neutral, msg)
}

fn count_tools(snap: &ExternalMcpSnapshot, id: &str) -> String {
    let n = snap
        .servers
        .iter()
        .find(|s| s.id == id)
        .map_or(0, |s| s.tool_count);
    Format::plural(n, "tool", "tools")
}

impl WorkspaceWindow {
    pub(super) fn trigger_mcp_hub_refresh(&self, cx: &mut Context<Self>) {
        self.apps_refresh(
            Slot::McpSnap,
            |s| s.external_mcp_snapshot(),
            |st, snap| st.external_mcp = snap,
            cx,
        );
    }

    fn run_mcp(
        &self,
        clear_cfg: bool,
        work: impl FnOnce(&DesktopService) -> McpBgResult + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some((stamp, _, _)) = self.guard_apps_mutation(
            super::PostureRequirement::UnlockedLocal,
            "changing MCP servers",
            cx,
        ) else {
            return;
        };
        let g = stamp.service_generation;
        let st = self.apps_ui_mut(cx);
        if clear_cfg {
            st.mcp_config_server_id = None;
        }
        let slot = st.slot_mut(Slot::McpAction);
        let Some(seq) = slot.try_start() else { return };
        cx.notify();
        let svc = self.service.clone();
        spawn_bg_apply(
            cx,
            move || match work(&svc) {
                Ok(result) => result,
                Err(message) => (
                    svc.external_mcp_snapshot(),
                    Some((NoticeTone::SecurityOrange, message)),
                ),
            },
            move |t, (snapshot, note), cx| {
                let cur = t.apps_session_current(g, cx);
                t.update_apps_ui(cx, |st| {
                    if !st.slot_mut(Slot::McpAction).finish(seq) || !cur {
                        return;
                    }
                    st.external_mcp = snapshot;
                    if let Some((tone, message)) = note {
                        st.set_notice(tone, message);
                    }
                });
            },
        );
    }

    fn run_mcp_op(
        &self,
        clear_cfg: bool,
        note: Option<(NoticeTone, String)>,
        op: impl FnOnce(&DesktopService) -> Result<ExternalMcpSnapshot, ServiceError> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.run_mcp(
            clear_cfg,
            move |svc| Ok((op(svc).map_err(|e| e.to_string())?, note)),
            cx,
        );
    }

    fn mcp_refresh_one(&self, id: String, name: Option<String>, cx: &mut Context<Self>) {
        self.run_mcp(
            false,
            move |svc| {
                let s = svc
                    .external_mcp_refresh_tools(&id)
                    .map_err(|e| e.to_string())?;
                let msg = name.map_or_else(
                    || "Tools refreshed.".into(),
                    |nm| format!("Connected to {nm} ({} ready).", count_tools(&s, &id)),
                );
                Ok((s, Some((NoticeTone::LiveGreen, msg))))
            },
            cx,
        );
    }

    fn open_mcp_draft(
        &mut self,
        meta: (bool, String, String, String, Option<String>),
        cfg: (
            String,
            String,
            &ExternalMcpTransport,
            ExternalMcpPolicyMode,
            bool,
        ),
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (is_http, cmd, args, key) = match cfg.2 {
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
        let mut input = |i: usize, remote: bool, value: &str| {
            let hint = match i {
                0 => "zotero",
                1 => "Zotero",
                2 if remote => "https://mcp.example.com/mcp",
                2 => "uvx or /path/to/bin",
                3 => "zotero-mcp",
                4 if remote => "Authorization",
                4 => "API_KEY (optional)",
                _ => "Sealed in Cloak vault (optional)",
            };
            cx.new(|cx| {
                let mut input = InputCap::capped_input(w, cx, hint, CAPS[i]);
                if !value.is_empty() {
                    input.set_value(value.to_owned(), w, cx);
                }
                input.masked(i == 5)
            })
        };
        let vals = [cfg.0, cfg.1, cmd, args, key, String::new()];
        let fields = std::array::from_fn(|i| input(i, is_http, &vals[i]));
        let other_transport = [2, 4, 5].map(|i| input(i, !is_http, ""));
        let draft = McpSetupDraft {
            is_edit: meta.0,
            title: meta.1,
            provider: meta.2,
            description: meta.3,
            setup_hint: meta.4,
            is_http,
            policy: cfg.3,
            mask_pii: cfg.4,
            fields,
            other_transport,
        };
        self.clear_mcp_overlays(w, cx);
        self.update_apps_ui(cx, |st| st.mcp_setup_draft = Some(draft));
    }

    fn open_mcp_setup_custom(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let t = ExternalMcpTransport::Stdio {
            command: String::new(),
            args: Vec::new(),
            env_keys: Vec::new(),
        };
        self.open_mcp_draft(
            (
                false,
                "Add custom MCP server".into(),
                "Custom".into(),
                String::new(),
                None,
            ),
            (
                String::new(),
                String::new(),
                &t,
                ExternalMcpPolicyMode::ReadOnly,
                true,
            ),
            w,
            cx,
        );
    }

    fn open_mcp_edit(
        &mut self,
        s: &ExternalMcpServerView,
        hint: Option<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_mcp_draft(
            (
                true,
                format!("Edit {}", s.name),
                s.provider.clone(),
                s.description.clone(),
                hint,
            ),
            (
                s.id.clone(),
                s.name.clone(),
                &s.transport,
                s.policy,
                s.mask_pii,
            ),
            w,
            cx,
        );
    }

    fn open_mcp_from_template(
        &mut self,
        tpl: &PopularMcpTemplate,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ex = self
            .apps_ui(cx)
            .and_then(|st| st.external_mcp.servers.iter().find(|s| s.id == tpl.id))
            .cloned();
        let hint = Some(tpl.setup_hint.clone());
        match ex {
            Some(s) => self.open_mcp_edit(&s, hint, w, cx),
            None => self.open_mcp_draft(
                (
                    false,
                    format!("Set up {}", tpl.name),
                    tpl.provider.clone(),
                    tpl.description.clone(),
                    hint,
                ),
                (
                    tpl.id.clone(),
                    tpl.name.clone(),
                    &tpl.transport,
                    tpl.default_policy,
                    true,
                ),
                w,
                cx,
            ),
        }
    }

    fn clear_mcp_overlays(&self, w: &mut Window, cx: &mut Context<Self>) {
        let (sec, ta) = self
            .apps_ui(cx)
            .map(|st| {
                (
                    st.mcp_setup_draft
                        .as_ref()
                        .map(|d| [d.fields[5].clone(), d.other_transport[2].clone()]),
                    st.mcp_import_textarea.clone(),
                )
            })
            .unwrap_or((None, None));
        for inp in sec.into_iter().flatten() {
            inp.update(cx, |i, cx| i.set_value("", w, cx));
        }
        if let Some(ta) = ta {
            ta.update(cx, |t, cx| t.set_value("", w, cx));
        }
        self.update_apps_ui(cx, |st| {
            st.mcp_config_server_id = None;
            st.mcp_setup_draft = None;
            st.mcp_import_open = false;
            st.mcp_import_textarea = None;
        });
    }

    fn submit_mcp_setup_draft(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.apps_ui(cx).and_then(|st| st.mcp_setup_draft.clone()) else {
            return;
        };
        let v: [String; 6] =
            std::array::from_fn(|i| d.fields[i].read(cx).value().trim().to_owned());
        let id = match sanitize_server_id(if v[0].is_empty() { &v[1] } else { &v[0] }) {
            Ok(slug) => slug,
            Err(e) => return self.apps_note(NoticeTone::SecurityOrange, e.to_string(), cx),
        };
        let name = if v[1].is_empty() {
            id.clone()
        } else {
            v[1].clone()
        };
        let (mut env_s, mut hdr_s, has_sec) = (
            BTreeMap::new(),
            BTreeMap::new(),
            !v[4].is_empty() && !v[5].is_empty(),
        );
        let keys = if has_sec {
            vec![v[4].clone()]
        } else {
            Vec::new()
        };
        let transport = if d.is_http {
            if has_sec {
                hdr_s.insert(v[4].clone(), v[5].clone());
            }
            ExternalMcpTransport::StreamableHttp {
                url: v[2].clone(),
                header_keys: keys,
            }
        } else {
            if has_sec {
                env_s.insert(v[4].clone(), v[5].clone());
            }
            let args = v[3].split_whitespace().map(str::to_owned).collect();
            ExternalMcpTransport::Stdio {
                command: v[2].clone(),
                args,
                env_keys: keys,
            }
        };
        let req = ExternalMcpUpsertRequest {
            id: id.clone(),
            name: name.clone(),
            provider: if d.provider.is_empty() {
                "Custom".into()
            } else {
                d.provider
            },
            description: d.description,
            requires_network: transport.is_remote_endpoint(),
            transport,
            enabled: true,
            policy: d.policy,
            mask_pii: d.mask_pii,
            env_secrets: env_s,
            header_secrets: hdr_s,
        };
        self.clear_mcp_overlays(w, cx);
        self.run_mcp(
            false,
            move |svc| {
                let snap = svc
                    .external_mcp_add_or_update(req)
                    .map_err(|e| e.to_string())?;
                match svc.external_mcp_refresh_tools(&id) {
                    Ok(live) => Ok((
                        live.clone(),
                        Some((
                            NoticeTone::LiveGreen,
                            format!(
                                "Saved & connected {name} ({} ready).",
                                count_tools(&live, &id)
                            ),
                        )),
                    )),
                    Err(e) => Ok((
                        svc.external_mcp_snapshot(),
                        Some((
                            NoticeTone::InfoBlue,
                            format!(
                                "Saved {name} ({} configured). Connect note: {e}",
                                snap.servers.len()
                            ),
                        )),
                    )),
                }
            },
            cx,
        );
    }

    pub(super) fn render_mcp_hub_tab(
        &self,
        ui: &AppsUiState,
        stamp: AppsPostureStamp,
        paused: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let preview = self.is_any_break_ui_active(cx);
        let locked = stamp.locked || preview;
        let empty = ExternalMcpSnapshot::default();
        let snap = if locked { &empty } else { &ui.external_mcp };
        let busy = ui.slot(Slot::McpAction).busy;
        let mut catalog = if snap.catalog.is_empty() {
            cloak_core::external_mcp::popular_mcp_catalog()
        } else {
            snap.catalog.clone()
        };
        let local_only = stamp.offline || stamp.effective_profile == SecurityProfile::LocalOnly;
        if local_only {
            catalog.retain(|tpl| !tpl.requires_network);
        }
        let posture = if preview {
            None
        } else if locked {
            Some((
                NoticeTone::SecurityOrange,
                "Cloak is locked",
                "Unlock Cloak to connect, configure, or call external MCP servers.",
            ))
        } else if paused {
            Some((
                NoticeTone::SecurityOrange,
                "Connected Apps paused",
                "External MCP tool execution is paused until you resume Connected Apps.",
            ))
        } else if local_only {
            Some((
                NoticeTone::Neutral,
                Format::pick(stamp.offline, "Offline session", "Local only"),
                "Only local templates are shown. Remote servers are unavailable.",
            ))
        } else {
            None
        };
        let cfg = ui
            .mcp_config_server_id
            .as_deref()
            .and_then(|id| snap.servers.iter().find(|s| s.id == id));
        let ref_all = Btn::view(
            "mcp-hub-refresh-all",
            Format::pick(busy, "Working…", "Refresh All"),
            Btn::Ghost,
            locked || busy || snap.servers.is_empty(),
            |t, cx| {
                t.run_mcp(
                    false,
                    |svc| {
                        let n = svc
                            .external_mcp_snapshot()
                            .servers
                            .iter()
                            .filter(|s| {
                                s.enabled
                                    && s.blocked_reason.is_none()
                                    && svc.external_mcp_refresh_tools(&s.id).is_ok()
                            })
                            .count();
                        let msg = format!(
                            "Refreshed {}.",
                            Format::plural(n, "active MCP server", "active MCP servers")
                        );
                        Ok((
                            svc.external_mcp_snapshot(),
                            Some((NoticeTone::InfoBlue, msg)),
                        ))
                    },
                    cx,
                );
            },
            cx,
        );
        let hdr = PageHeader::new("MCP Hub")
            .compact()
            .right(ref_all)
            .render(cx);
        let manual = Btn::pair(
            Btn::v_win(
                "mcp-hub-add-custom",
                "Add custom server",
                Btn::Primary,
                locked,
                Self::open_mcp_setup_custom,
                cx,
            ),
            Btn::v_win(
                "mcp-hub-import-json",
                "Import mcp.json",
                Btn::Ghost,
                locked,
                |t, w, cx| t.open_mcp_import_modal(w, cx),
                cx,
            ),
        );
        let setup_hint = Format::pick(
            local_only,
            "Add a local command or import mcp.json. Remote connections are paused.",
            "Add a local command, connect via HTTPS or import mcp.json.",
        );
        // Opening a form from a scrolled list must reveal it immediately.
        let editing = cfg.is_some() || ui.mcp_import_open || ui.mcp_setup_draft.is_some();
        UiSurface::scroll_pane(if editing {
            "apps-mcp-editor-scroll"
        } else {
            "apps-mcp-hub-scroll"
        })
        .child(hdr)
        .children(posture.map(|(t, h, b)| PostureBanner::note(t, h, b, cx)))
        .children(snap.store_error.clone().map(|e| {
            PostureBanner::note(
                NoticeTone::SecurityOrange,
                "External MCP config warning",
                e,
                cx,
            )
        }))
        .children(
            ui.mcp_setup_draft
                .as_ref()
                .map(|d| self.render_mcp_setup_modal(d, busy, window, cx)),
        )
        .when(ui.mcp_import_open, |el| {
            let (posture, tor_ok) = self.service.external_mcp_posture();
            let writable = !self.is_any_break_ui_active(cx)
                && !self.service.is_fixture_mode()
                && !self.service.has_external_readonly_host()
                && !stamp.locked;
            el.child(import::render_review(
                ui,
                (posture, tor_ok, writable, busy),
                move |digest, selected, t: &mut Self, w, cx| {
                    t.submit_mcp_import(&digest, &selected, stamp, w, cx);
                },
                |t: &mut Self, w, cx| t.clear_mcp_overlays(w, cx),
                window,
                cx,
            ))
        })
        .children(cfg.map(|s| self.render_mcp_config_sheet(s, locked, busy, window, cx)))
        .child(self.render_connected_servers(snap, locked, busy, cx))
        .child(UiSurface::group_rows(
            "mcp-hub-manual-bar",
            [Row::sub("Add a server", setup_hint, manual, cx)],
            cx,
        ))
        .child(self.render_popular_mcps(
            snap,
            &catalog,
            stamp.service_generation,
            locked,
            cx,
        ))
    }

    fn render_connected_servers(
        &self,
        snap: &ExternalMcpSnapshot,
        locked: bool,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let tok = if snap.estimated_schema_tokens > 0 {
            format!(" · ~{} schema tokens", snap.estimated_schema_tokens)
        } else {
            String::new()
        };
        let sub = format!(
            "{} ready across {} enabled{tok} · {} redactions applied",
            Format::plural(snap.ready_tool_count, "tool", "tools"),
            snap.enabled_server_count,
            snap.total_redactions
        );
        let rows: Vec<AnyElement> = snap
            .servers
            .iter()
            .map(|s| {
                let (tone, st_txt) = server_status_summary(s);
                let (id_r, nm_r, id_c, id_t) =
                    (s.id.clone(), s.name.clone(), s.id.clone(), s.id.clone());
                let meta = if s.total_calls > 0 || s.redactions_applied > 0 {
                    format!(
                        "{} · {} · {} redactions",
                        s.policy.label(),
                        Format::plural(s.total_calls as usize, "call", "calls"),
                        s.redactions_applied
                    )
                } else {
                    format!("{} · {}", s.policy.label(), s.transport_label)
                };
                let ref_dis = locked || busy || !s.enabled || s.blocked_reason.is_some();
                let sw_id = format!("mcp-toggle-{}", s.id);
                let sw = Switch::new(sw_id.clone())
                    .accessibility_id(sw_id)
                    .accessibility_label(format!("Toggle {}", s.name))
                    .checked(s.enabled)
                    .disabled(locked || busy)
                    .on_click(cx.listener(move |t, c: &bool, _, cx| {
                        let (id, on) = (id_t.clone(), *c);
                        t.run_mcp_op(
                            false,
                            None,
                            move |s| s.external_mcp_set_enabled(&id, on),
                            cx,
                        );
                    }));
                let ctrl = UiSurface::row_wrap()
                    .flex_shrink_0()
                    .child(
                        Btn::view(
                            format!("mcp-refresh-{}", s.id),
                            "Refresh",
                            Btn::Ghost,
                            ref_dis,
                            move |t, cx| t.mcp_refresh_one(id_r.clone(), Some(nm_r.clone()), cx),
                            cx,
                        )
                        .accessibility_label(format!("Refresh {}", s.name)),
                    )
                    .child(
                        Btn::v_win(
                            format!("mcp-configure-{}", s.id),
                            "Configure",
                            Btn::Ghost,
                            locked,
                            move |t, w, cx| {
                                let id = id_c.clone();
                                let open = t
                                    .apps_ui(cx)
                                    .and_then(|st| st.mcp_config_server_id.as_deref())
                                    == Some(&id);
                                t.clear_mcp_overlays(w, cx);
                                if !open {
                                    t.update_apps_ui(cx, |st| st.mcp_config_server_id = Some(id));
                                }
                            },
                            cx,
                        )
                        .accessibility_label(format!("Configure {}", s.name)),
                    )
                    .child(sw);
                let info = v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        div()
                            .text_sm()
                            .font_medium()
                            .truncate()
                            .child(s.name.clone()),
                    )
                    .when_else(
                        tone == NoticeTone::SecurityOrange,
                        |col| {
                            col.child(
                                UiSurface::selectable_text(
                                    format!("mcp-failure-{}", s.id),
                                    st_txt.clone(),
                                    cx,
                                )
                                .text_color(cx.theme().warning),
                            )
                        },
                        |col| col.child(StatusPill::label(st_txt.clone(), tone, cx)),
                    )
                    .child(UiSurface::quiet(meta, cx).min_w_0().max_w_full());
                UiSurface::bar()
                    .id(format!("mcp-server-row-{}", s.id))
                    .px_3()
                    .py_2p5()
                    .gap_2p5()
                    .justify_between()
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w(px(180.))
                            .gap_2p5()
                            .items_center()
                            .child(BrandMark::icon(server_icon(&s.id, s.requires_network), 15.))
                            .child(info),
                    )
                    .child(ctrl)
                    .into_any_element()
            })
            .collect();
        FormPageBuilder::group_section(
            Format::pick(
                rows.is_empty(),
                "mcp-hub-connected-empty",
                "mcp-hub-connected-servers",
            ),
            format!("Configured MCP Servers ({})", snap.servers.len()),
            Some(sub.into()),
            rows,
            Some("No servers connected yet.".into()),
            cx,
        )
    }

    fn render_mcp_config_sheet(
        &self,
        s: &ExternalMcpServerView,
        locked: bool,
        busy: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (sid_p, sid_r, sid_d, nm_d, edit_s) = (
            s.id.clone(),
            s.id.clone(),
            s.id.clone(),
            s.name.clone(),
            s.clone(),
        );
        let tools_el: AnyElement = if s.tools.is_empty() {
            EmptyState::quiet_group(
                "mcp-config-tools-empty",
                "No tools discovered yet. Click Refresh Tools to inspect this server's catalog.",
                cx,
            )
            .into_any_element()
        } else {
            let rows: Vec<_> = s
                .tools
                .iter()
                .map(|tool| {
                    let (sid, tn) = (s.id.clone(), tool.name.clone());
                    let title = if tool.likely_mutating {
                        format!("{} · Write", tool.name)
                    } else {
                        tool.name.clone()
                    };
                    let sub = if tool.description.is_empty() {
                        format!("Exposed as {}", tool.namespaced_name)
                    } else {
                        tool.description.clone()
                    };
                    Row::view_switch(
                        title,
                        sub,
                        (
                            format!("mcp-tool-toggle-{}-{}", s.id, tool.name),
                            tool.enabled,
                            locked || busy,
                        ),
                        move |t, on, cx| {
                            let (sid, tn) = (sid.clone(), tn.clone());
                            t.run_mcp_op(
                                false,
                                None,
                                move |s| s.external_mcp_set_tool_enabled(&sid, &tn, on),
                                cx,
                            );
                        },
                        cx,
                    )
                })
                .collect();
            ConfirmSheet::clamped_scroll("mcp-config-tools-scroll", window)
                .child(UiSurface::group_rows("mcp-config-tools-group", rows, cx))
                .into_any_element()
        };
        let ref_dis = locked || busy || !s.enabled || s.blocked_reason.is_some();
        let edit_btn = Btn::v_win(
            "mcp-config-edit",
            "Edit Connection",
            Btn::Ghost,
            locked || busy,
            move |t, w, cx| t.open_mcp_edit(&edit_s, None, w, cx),
            cx,
        );
        let bar = ActionBar::new("mcp-config-actions")
            .bordered_top(true)
            .primary(Btn::view(
                "mcp-config-refresh",
                "Refresh Tools",
                Btn::Primary,
                ref_dis,
                move |t, cx| t.mcp_refresh_one(sid_r.clone(), None, cx),
                cx,
            ))
            .secondary(edit_btn)
            .danger(Btn::view(
                "mcp-config-remove",
                "Remove Server",
                Btn::Danger,
                locked || busy,
                move |t, cx| {
                    let id = sid_d.clone();
                    let note = Some((NoticeTone::Neutral, format!("Removed {nm_d}.")));
                    t.run_mcp_op(true, note, move |s| s.external_mcp_remove(&id), cx);
                },
                cx,
            ))
            .render(cx);
        let note = format!(
            "{} · Cloak MCP Firewall active · {} · {} redactions",
            s.policy.short_note(),
            Format::plural(s.total_calls as usize, "call", "calls"),
            s.redactions_applied
        );
        ConfirmSheet::modal(
            "mcp-hub-config-sheet",
            format!("Configure {}", s.name),
            Some(s.transport_label.clone().into()),
            "mcp-config-close",
            cx.listener(|t, _, _, cx| t.update_apps_ui(cx, |st| st.mcp_config_server_id = None)),
            cx,
        )
        .child(SectionTabs::view_choices(
            "mcp-policy-choice",
            POLICIES,
            s.policy,
            move |t, pol, cx| {
                let id = sid_p.clone();
                let note = Some((
                    NoticeTone::InfoBlue,
                    format!("Policy updated to {}.", pol.label()),
                ));
                t.run_mcp_op(
                    false,
                    note,
                    move |s| s.external_mcp_set_policy(&id, pol),
                    cx,
                );
            },
            cx,
        ))
        .child(UiSurface::quiet(note, cx))
        .child(UiSurface::heading_xs(format!(
            "Tools ({} of {} enabled)",
            s.enabled_tool_count, s.tool_count
        )))
        .child(tools_el)
        .child(bar)
    }

    fn render_popular_mcps(
        &self,
        snap: &ExternalMcpSnapshot,
        catalog: &[PopularMcpTemplate],
        gen_id: u64,
        locked: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let cards: Vec<(String, Stateful<Div>)> = catalog
            .iter()
            .map(|tpl| {
                let cfg = snap.servers.iter().any(|s| s.id == tpl.id);
                let (t_clk, scope) = (
                    tpl.clone(),
                    Format::pick(tpl.requires_network, "HTTPS", "Local"),
                );
                let hdr = PageHeader::new(tpl.name.clone())
                    .compact()
                    .mark(BrandMark::icon(
                        server_icon(&tpl.id, tpl.requires_network),
                        14.,
                    ))
                    .subtitle(tpl.description.clone())
                    .right(UiSurface::quiet(scope, cx))
                    .render(cx);
                let btn = Btn::v_win(
                    format!("mcp-popular-setup-{}", tpl.id),
                    Format::pick(cfg, "Edit", "Set Up"),
                    Btn::active_kind(!cfg),
                    locked,
                    move |t, w, cx| t.open_mcp_from_template(&t_clk, w, cx),
                    cx,
                );
                let card = UiSurface::card(format!("mcp-popular-card-{}", tpl.id), cx)
                    .justify_between()
                    .child(hdr)
                    .child(h_flex().pt_1().justify_end().child(btn));
                (
                    format!("{} {} {} {scope}", tpl.id, tpl.name, tpl.description),
                    card,
                )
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
            gen_id,
            (210., 360., 10.),
            cards,
        )
        .heading("Popular MCPs", Some(catalog.len()))
        .trailing("Choose a server to review its setup.")
    }

    fn render_mcp_setup_modal(
        &self,
        d: &McpSetupDraft,
        busy: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let specs = [
            ("mcp-setup-name", "Display Name", 1, true),
            ("mcp-setup-id", "Server ID (slug)", 0, true),
            (
                "mcp-setup-cmd-or-url",
                Format::pick(d.is_http, "HTTPS Server URL", "Command"),
                2,
                true,
            ),
            (
                "mcp-setup-args",
                "Arguments (space-separated)",
                3,
                !d.is_http,
            ),
            (
                "mcp-setup-secret-key",
                Format::pick(
                    d.is_http,
                    "Header Name (e.g. Authorization)",
                    "Env Variable Name (optional)",
                ),
                4,
                true,
            ),
        ];
        let form = v_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .children(
                d.setup_hint
                    .clone()
                    .map(|h| PostureBanner::note(NoticeTone::InfoBlue, "Setup hint", h, cx)),
            )
            .child(SectionTabs::view_choices(
                "mcp-setup-transport",
                TRANSPORTS,
                d.is_http,
                |t, http, cx| {
                    t.update_apps_ui(cx, |st| {
                        if let Some(d) = st.mcp_setup_draft.as_mut().filter(|d| d.is_http != http) {
                            for (i, input) in [2, 4, 5].into_iter().zip(&mut d.other_transport) {
                                std::mem::swap(&mut d.fields[i], input);
                            }
                            d.is_http = http;
                        }
                    })
                },
                cx,
            ))
            .children(
                specs
                    .into_iter()
                    .filter(|s| s.3)
                    .map(|(id, l, i, _)| UiSurface::labeled_input(id, l, &d.fields[i], false, cx)),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(UiSurface::quiet(
                        "Secret Value (encrypted in Cloak vault, never logged)",
                        cx,
                    ))
                    .child(UiSurface::masked_input(
                        "mcp-setup-secret-val",
                        "Secret value",
                        &d.fields[5],
                        false,
                    )),
            )
            .child(SectionTabs::view_choices(
                "mcp-setup-policy",
                POLICIES,
                d.policy,
                |t, pol, cx| {
                    t.update_apps_ui(cx, |st| {
                        if let Some(d) = st.mcp_setup_draft.as_mut() {
                            d.policy = pol;
                        }
                    })
                },
                cx,
            ));
        let bar = ActionBar::new("mcp-setup-actions")
            .bordered_top(true)
            .primary(Btn::v_win(
                "mcp-setup-save",
                Format::pick(d.is_edit, "Save Changes", "Save & Connect"),
                Btn::Primary,
                busy,
                Self::submit_mcp_setup_draft,
                cx,
            ))
            .secondary(Btn::v_win_act(
                "mcp-setup-cancel",
                "Cancel",
                Btn::Ghost,
                |t, w, cx| t.clear_mcp_overlays(w, cx),
                cx,
            ))
            .render(cx);
        ConfirmSheet::modal(
            "mcp-hub-setup-modal",
            d.title.clone(),
            Some("Configured behind Cloak's automatic secret blocking & PII firewall.".into()),
            "mcp-setup-close",
            cx.listener(|t, _, w, cx| t.clear_mcp_overlays(w, cx)),
            cx,
        )
        .child(ConfirmSheet::clamped_scroll("mcp-setup-scroll", window).child(form))
        .child(bar)
    }

    fn open_mcp_import_modal(&self, w: &mut Window, cx: &mut Context<Self>) {
        self.clear_mcp_overlays(w, cx);
        let ta = import::new_import_textarea(w, cx);
        self.update_apps_ui(cx, |st| {
            st.mcp_import_textarea = Some(ta);
            st.mcp_import_open = true;
        });
    }

    fn submit_mcp_import(
        &self,
        expected_digest: &str,
        selected: &BTreeSet<String>,
        stamp: AppsPostureStamp,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_any_break_ui_active(cx) {
            return;
        }
        let Some(ta) = self.apps_ui(cx).and_then(|s| s.mcp_import_textarea.clone()) else {
            return;
        };
        let sess = self.session.read(cx);
        let stale = sess.locked
            || sess.service_generation != stamp.service_generation
            || sess.policy_epoch != stamp.policy_epoch;
        let raw = ta.read(cx).value().to_string();
        if stale || import::input_digest(&raw) != expected_digest {
            let msg = "The import changed. Check the preview.";
            return self.apps_note(NoticeTone::SecurityOrange, msg, cx);
        }
        self.clear_mcp_overlays(w, cx);
        let selected = selected.clone();
        self.run_mcp(
            false,
            move |svc| import::execute_import(svc, &raw, stamp, &selected),
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{AppsUiState, NoticeTone, server_status_summary};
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
