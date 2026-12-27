//! The shield and token estimate share the thread's effective tool list.
use super::*;

impl ChatSphereSurface {
    pub(super) fn sync_shield_mcp(
        &self,
        cache: &Entity<ShieldMcpCache>,
        key: Option<ShieldMcpKey>,
        w: &Window,
        cx: &mut App,
    ) -> WorkspaceMcpTools {
        if cache.read(cx).key == key {
            return cache.read(cx).tools.clone();
        }
        let seq = cache.update(cx, |c, _| {
            c.seq = c.seq.wrapping_add(1);
            c.key = key.clone();
            c.tools = WorkspaceMcpTools::default();
            c.seq
        });
        if let Some(key) = key {
            let (weak, window, service) =
                (cache.downgrade(), w.window_handle(), self.service.clone());
            cx.spawn(async move |cx| {
                let tools = cx
                    .background_executor()
                    .spawn(async move { service.workspace_thread_mcp_tools(&key.thread) })
                    .await;
                let changed = weak
                    .update(cx, |c, _| {
                        if c.seq != seq {
                            return false;
                        }
                        c.tools = tools;
                        true
                    })
                    .unwrap_or(false);
                if changed {
                    let _ = window.update(cx, |_, w, _| w.refresh());
                }
            })
            .detach();
        }
        WorkspaceMcpTools::default()
    }
}

#[derive(Clone, PartialEq, Eq)]

pub(super) struct ShieldMcpKey {
    pub(super) session: u64,
    pub(super) policy: u64,
    pub(super) revision: u64,
    pub(super) thread: String,
    pub(super) mode: ChatMode,
    pub(super) route: String,
    pub(super) grant: Option<(String, u64)>,
}

#[derive(Default)]
pub(super) struct ShieldMcpCache {
    key: Option<ShieldMcpKey>,
    seq: u64,
    tools: WorkspaceMcpTools,
}

impl ShieldMcpCache {
    pub(super) fn clear(&mut self) {
        self.seq = self.seq.wrapping_add(1);
        self.key = None;
        self.tools = WorkspaceMcpTools::default();
    }
}

pub(super) fn render_shield_mcp_popover(
    t: Option<&ConversationThread>,
    grant: Option<&ProjectGrant>,
    tools: &WorkspaceMcpTools,
    tight: bool,
    vc: &ChatViewCtx<'_>,
    cx: &App,
) -> Popover {
    let (ctx, door) = (vc.ctx(), vc.service.door_gateway_snapshot());
    let mode = t.map_or(ChatMode::Ask, |t| t.mode);
    let isolated = t.is_some_and(|t| t.exclude_personal_context || t.return_destination.is_some());
    let has_grant = grant.is_some_and(|g| !g.revoked);
    let route_def = route_by_id(vc.route);
    let route_allowed = route_def.route_id == vc.route
        && route_def.is_allowed(vc.sess.security_profile, vc.sess.offline_session_enforced);
    let active_builtins = t
        .filter(|_| route_allowed && has_grant && mode == ChatMode::Agent)
        .map(|t| vc.service.workspace_worker_tools(&t.id))
        .unwrap_or_default();
    let (builtin, mcp_count) = (active_builtins.len(), tools.tools.len());
    let (total, p) = (builtin.saturating_add(mcp_count), &door.active_policy);
    let prof = if door.paranoid.enabled {
        "Paranoid Mode"
    } else if vc.sess.offline_session_enforced {
        "Strict Offline"
    } else {
        match vc.sess.security_profile {
            SecurityProfile::LocalOnly => "Local only",
            SecurityProfile::AnonCloud => "Anonymous cloud",
            SecurityProfile::PrivateCloud => "Private cloud",
        }
    };
    let route = route_def.privacy_label;
    let on = p.block_secrets || p.mask_entities || door.paranoid.enabled;
    let trig_txt = if total > 0 {
        format!("Shield · {}", Format::plural(total, "tool", "tools"))
    } else if p.mask_entities {
        "Shield · PII Mask".into()
    } else {
        "Shield".into()
    };
    let (ic, fg) = if on {
        (LucideIcon::ShieldCheck, cx.theme().primary)
    } else {
        (LucideIcon::Shield, cx.theme().muted_foreground)
    };
    let trig = Button::new("chat-composer-shield-mcp-btn")
        .xsmall()
        .h_6()
        .px_2()
        .secondary()
        .accessibility_label(trig_txt.clone())
        .tooltip("Privacy posture, PII mask status, and active MCP tools")
        .child(
            h_flex()
                .items_center()
                .gap_1()
                .child(BrandMark::icon(ic, 13.).text_color(fg))
                .when(!tight, |r| r.child(div().text_xs().child(trig_txt))),
        );
    let sub = match t {
        Some(_) => format!("{prof} · {route} · {} mode", mode.label()),
        None => format!("{prof} · {route}"),
    };
    let prot = vec![
        format!(
            "Secret blocking: {} · Entity PII mask: {}",
            Format::pick(p.block_secrets, "Active", "Off"),
            Format::pick(p.mask_entities, "Active", "Off")
        ),
        format!(
            "Neural PII masking: {}",
            Format::pick(p.neural_pii_enabled, "Active", "Off (opt-in)")
        ),
    ];
    let mut mcp_lines = Vec::new();
    if builtin > 0 {
        mcp_lines.push(format!("Workspace · {}", active_builtins.join(", ")));
    } else if mode == ChatMode::Agent && !has_grant {
        mcp_lines.push("Choose a folder for workspace tools.".into());
    } else if mode == ChatMode::Agent {
        mcp_lines.push("Choose an Agent model for workspace tools.".into());
    }
    let reason = if vc.sess.apps_paused {
        "Connected Apps paused"
    } else if isolated || door.paranoid.enabled {
        "MCP off for this chat"
    } else if !matches!(vc.route, "local" | "external_local") || !route_allowed {
        "Use a local model for MCP"
    } else if tools.store_unavailable {
        "Check tool settings in MCP Hub"
    } else if tools.server_count > 0 {
        mcp_lines.push(format!(
            "{} from {}",
            Format::plural(mcp_count, "tool", "tools"),
            Format::plural(tools.server_count, "local MCP server", "local MCP servers")
        ));
        ""
    } else if tools.non_readonly_unavailable {
        "Choose a read-only server for Agent"
    } else if tools.approval_unavailable {
        "Ask can’t use tools that require review"
    } else if tools.remote_unavailable {
        "Choose a local MCP server"
    } else {
        "No MCP tools available"
    };
    if !reason.is_empty() {
        mcp_lines.push(reason.to_owned());
    }
    Popover::new("chat-shield-mcp-popover")
        .trigger(trig)
        .content(move |_, w, cx| {
            let mcp = ctx.act(
                "chat-popover-manage-mcp-hub",
                "Manage MCP Hub",
                Btn::Primary,
                |c, w, cx| {
                    c.navigate(
                        Dest::Apps {
                            sub: AppsSubRoute::McpHub,
                        },
                        w,
                        cx,
                    )
                },
            );
            let sec = ctx.nav_btn(
                "chat-popover-security-settings",
                "Security",
                Dest::Settings {
                    sub: SettingsSubRoute::General,
                },
            );
            v_flex()
                .id("chat-shield-mcp-popover-body")
                .w((w.viewport_size().width - px(32.)).min(px(300.)))
                .gap_2()
                .child(
                    UiSurface::col()
                        .gap_0p5()
                        .child(UiSurface::heading_xs("Privacy Shield & MCP Tools"))
                        .child(UiSurface::quiet(sub.clone(), cx)),
                )
                .child(info_box("Protection", &prot, cx))
                .child(info_box("Active Tools & MCP Hub", &mcp_lines, cx))
                .child(Btn::pair(mcp, sec))
        })
}
