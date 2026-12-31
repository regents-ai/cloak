//! Connected Apps -> Live Activity (recent Door requests + SQLite ledger) and Permissions
//! (`permissions/grants.json` + Independently Authoritative MCP Authz Matrix).

mod inspector;
mod routing_map;

use super::break_ui::{
    LiveActivityRow, build_extra_activity_rows, preview_perm_grants, preview_routing_snapshot,
};
use super::state::{
    AppsPostureStamp, AppsUiState, LiveActivityViewMode, Slot, load_permission_grants_readonly,
    reject_store_and_lock_symlink, store_notice,
};
use crate::integration_shell::PostureRequirement;
use crate::shared_shell::LayoutTier;
use crate::workspace::WorkspaceWindow;
use cloak_core::app_platform::{
    DEFAULT_JOURNAL_MAX_BYTES, DomainMcpDescriptor, domain_mcp_registry, read_bounded_json,
};
use cloak_core::permissions::{ContextPermissionScope, PermissionDuration, PermissionGrant};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::state::ActivityEntryDto;
use cloak_desktop_service::domains::door_gateway::ConnectedActivity;
use cloak_desktop_service::domains::types::{DoorRoutingOutcome, DoorTransportKind};
use cloak_platform::chrome::{AppsSubRoute, CloakDestination};
use cloak_ui_kit::{
    BreakUiMode, Btn, EmptyState, FormPageBuilder, Format, LucideIcon, NoticeTone, PageHeader,
    PostureBanner, Row, SearchInput, SectionTabs, StatusPill, ThemeTokens, UiSurface, VirtualList,
};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde::Deserialize;
use std::sync::OnceLock;
use uuid::Uuid;

const MATRIX_JSON: &str = include_str!("../../../../../../reference/mcp-authz-matrix.v1.json");
const CATS: &[(&str, &str)] = &[
    ("All", "All"),
    ("Firewall", "Firewall"),
    ("Permissions", "Permissions"),
    ("Proposals", "Proposals"),
    ("Lifecycle", "Lifecycle"),
];
const POST_PATHS: &[&str] = &[
    "/v1/chat/completions",
    "/v1/completions",
    "/v1/messages",
    "/v1/responses",
    "/v1/embeddings",
    "/v1/decisions",
    "/v1/systemone",
];

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct McpMatrixDoc {
    domains: Vec<McpMatrixDomainEntry>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct McpMatrixDomainEntry {
    domain_id: String,
    prefixes: Vec<String>,
    remote_allowed_by_default: bool,
    explicit_remote_allowlist: Vec<String>,
    requires_proposal_for_mutations: bool,
    reviewed_by: String,
}

fn bundled_mcp_matrix() -> &'static McpMatrixDoc {
    static MATRIX: OnceLock<McpMatrixDoc> = OnceLock::new();
    MATRIX.get_or_init(|| serde_json::from_str(MATRIX_JSON).expect("mcp-authz-matrix valid"))
}

fn matches_reg(id: &str, reg: &DomainMcpDescriptor) -> bool {
    reg.domain_id == id
        || matches!(
            (id, reg.domain_id),
            ("science_bio_mol", "science")
                | ("agent_home_packs", "agent_home")
                | ("regents_work", "regents")
        )
}

fn door_row(e: &ActivityEntryDto) -> LiveActivityRow {
    let m = if POST_PATHS.contains(&e.endpoint.as_str()) {
        "POST "
    } else {
        ""
    };
    let outcome = match e.stage.as_str() {
        "answered" if e.shielded_count > 0 => "Scrubbed",
        "answered" => "Allowed",
        "blocked" => "Blocked",
        "cancelled" | "canceled" => "Cancelled",
        _ => "Failed",
    };
    LiveActivityRow {
        request_id: Some(e.id),
        seq: 0,
        category: "Firewall",
        source: cloak_core::redact_diagnostic_text(&e.app_name),
        title: format!("{m}{} · {}", e.endpoint, e.stage),
        detail: format!(
            "HTTP {} · {} ms",
            e.status_code,
            Format::thousands(e.duration_ms)
        ),
        outcome,
        timestamp_label: e.timestamp.format("%b %d · %H:%M:%S UTC").to_string(),
    }
}

fn activity_row(ev: ConnectedActivity) -> LiveActivityRow {
    match ev {
        ConnectedActivity::Request(e) => door_row(&e),
        ConnectedActivity::Permission(e) => {
            let outcome = match e.decision.as_str() {
                "allowed" => "Allowed",
                "denied" => "Denied",
                "hard_blocked" => "Blocked",
                "revoked" => "Revoked",
                _ => "Logged",
            };
            LiveActivityRow {
                request_id: None,
                seq: 0,
                category: "Permissions",
                source: e.app_name,
                title: e.scope.title().into(),
                detail: e.detail,
                outcome,
                timestamp_label: e.timestamp.format("%b %d · %H:%M UTC").to_string(),
            }
        }
    }
}

fn render_act_row(
    r: &LiveActivityRow,
    ix: usize,
    expanded: bool,
    compact: bool,
    cx: &mut Context<WorkspaceWindow>,
) -> AnyElement {
    let tone = match r.outcome {
        "Allowed" | "Scrubbed" => NoticeTone::LiveGreen,
        "Blocked" | "Denied" | "Failed" => NoticeTone::ErrorRed,
        "Revoked" => NoticeTone::SecurityOrange,
        _ => NoticeTone::Neutral,
    };
    let system = r.seq > 0 && r.source == "system";
    let right = h_flex()
        .flex_shrink_0()
        .gap_2()
        .items_center()
        .when(system, |el| {
            let seq = r.seq;
            el.child(
                Btn::symbol(
                    ("activity-details", ix),
                    Format::pick(expanded, "Hide details", "Show details"),
                    if expanded {
                        LucideIcon::ChevronUp
                    } else {
                        LucideIcon::ChevronDown
                    },
                    cx.listener(move |t, _, _, cx| {
                        t.update_apps_ui(cx, |st| {
                            st.activity_detail_seq = (!expanded).then_some(seq)
                        })
                    }),
                )
                .aria_expanded(expanded)
                .accessibility_label(format!("Details for {} · #{seq}", r.title)),
            )
        })
        .when(!system, |el| {
            el.child(StatusPill::label(r.outcome, tone, cx))
        })
        .when(!compact, |el| {
            let ts = UiSurface::quiet(r.timestamp_label.clone(), cx);
            el.child(ts.font_features(ThemeTokens::tabular_nums()))
        });
    let id_el = r
        .request_id
        .map_or_else(|| ("apps-act-row", ix).into(), ElementId::Uuid);
    let (title, mut sub) = if system {
        let title = r
            .detail
            .strip_prefix("Deep link navigated to sphere '")
            .and_then(|s| s.strip_suffix(")."))
            .and_then(|s| s.split_once("' (sub="))
            .map(|(sphere, page)| {
                let label = |s: &str| {
                    let mut s = s.replace(['-', '_'], " ");
                    if let Some(first) = s.get_mut(0..1) {
                        first.make_ascii_uppercase();
                    }
                    s
                };
                if page == "default" {
                    label(sphere)
                } else {
                    format!("{} › {}", label(sphere), label(page))
                }
            })
            .unwrap_or_else(|| r.detail.clone());
        let sub = if expanded {
            format!("{} · #{} · {}", r.title, r.seq, r.source)
        } else {
            r.category.to_string()
        };
        (title, sub)
    } else {
        (
            r.title.clone(),
            format!("{} · {}", Format::middle_truncate(&r.source, 36), r.detail),
        )
    };
    if compact {
        sub.push_str(" · ");
        sub.push_str(&r.timestamp_label);
    }
    let item = VirtualList::row(
        id_el,
        48.0,
        cx.theme().border,
        title,
        Some(sub.into()),
        right,
        cx,
    );
    let Some(id) = r.request_id else {
        return item.into_any_element();
    };
    let lbl = format!(
        "Inspect request from {} · {} · {} · {}",
        r.source, r.title, r.outcome, r.timestamp_label
    );
    item.role(Role::Button)
        .aria_label(lbl)
        .tab_index(0)
        .cursor_pointer()
        .hover(|s| s.bg(cx.theme().accent))
        .focus_visible(|s| s.bg(cx.theme().accent))
        .on_click(cx.listener(move |t, _, w, cx| t.inspect_door_request(id, w, cx)))
        .test_support()
        .into_any_element()
}

impl WorkspaceWindow {
    pub(super) fn trigger_permissions_refresh(&mut self, cx: &mut Context<Self>) {
        self.apps_refresh(
            Slot::Perm,
            |s| load_permission_grants_readonly(&s.data_dir()),
            |st, (grants, err)| {
                st.perm_grants = grants;
                st.perm_grants_error = err;
            },
            cx,
        );
    }

    fn trigger_revoke_grant(&self, gid: String, cx: &mut Context<Self>) {
        if self.is_any_break_ui_active(cx) {
            return self.update_apps_ui(cx, |st| {
                st.dismissed_preview_ids.insert(gid);
            });
        }
        let Ok(uuid) = Uuid::parse_str(&gid) else {
            return self.apps_note(
                NoticeTone::SecurityOrange,
                "Invalid permission grant ID.",
                cx,
            );
        };
        let work = move |dir: &std::path::Path,
                         svc: &cloak_desktop_service::DesktopService,
                         _: String,
                         _: u16| {
            let p = dir.join("permissions");
            let g_path = p.join("grants.json");
            let res = reject_store_and_lock_symlink(&g_path, "permission grant store")
                .and_then(|()| reject_store_and_lock_symlink(&p.join("audit.json"), "permission audit store"))
                .and_then(|()| {
                    read_bounded_json::<Vec<PermissionGrant>>(&g_path, DEFAULT_JOURNAL_MAX_BYTES)
                        .map_err(|e| format!("Permission grant store is unreadable or corrupted (left intact): {e}"))
                })
                .and_then(|_| svc.revoke_context_permission_grant(uuid));
            (res, load_permission_grants_readonly(dir))
        };
        let apply = |st: &mut AppsUiState, (res, (grants, err)): (Result<bool, String>, _)| {
            st.perm_grants = grants;
            st.perm_grants_error = err;
            match res {
                Ok(ok) => st.set_notice(
                    NoticeTone::InfoBlue,
                    if ok {
                        "Revoked permission grant in permissions/grants.json."
                    } else {
                        "Permission grant was already revoked or expired."
                    },
                ),
                Err(msg) => st.set_notice(NoticeTone::SecurityOrange, msg),
            }
        };
        self.run_apps_op(
            Slot::Perm,
            PostureRequirement::UnlockedLocal,
            "revoking a permission grant",
            work,
            apply,
            cx,
        );
    }

    fn current_door_activity(&self, cx: &App) -> Option<Vec<ActivityEntryDto>> {
        let sess = self.session.read(cx);
        let ok = !sess.locked && !self.is_any_break_ui_active(cx);
        ok.then(|| {
            self.service
                .door_recent_activity(sess.service_generation)
                .ok()
        })
        .flatten()
    }

    fn inspect_door_request(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_review.is_some() {
            self.close_review(window, cx);
        }
        let dest = CloakDestination::Apps {
            sub: AppsSubRoute::LiveActivity,
        };
        self.navigate_destination(dest, window, cx);
        if !self.session.read(cx).locked
            && (self.is_any_break_ui_active(cx) || self.current_door_activity(cx).is_some())
        {
            self.update_apps_ui(cx, |st| st.pending_inspect_request_id = Some(id));
        }
    }

    fn load_activity_rows(
        &self,
        ui: &AppsUiState,
        recent: &[ActivityEntryDto],
        cx: &mut Context<Self>,
    ) -> Option<Vec<LiveActivityRow>> {
        let sess = self.session.read(cx);
        let audit = self.service.data_dir().join("permissions/audit.json");
        let key = (
            self.service.activity_cursor(sess.service_generation).ok()?,
            recent.first().map(|r| r.id),
            cloak_core::file_stamp(&audit),
        );
        if ui.cached_audit_key == Some(key) {
            return Some(ui.cached_audit_rows.clone());
        }
        let g = sess.service_generation;
        let audit = self.service.ledger_activity(g).ok()?;
        let mut fresh: Vec<_> = self
            .service
            .list_unified_activity(g)
            .ok()?
            .into_iter()
            .map(activity_row)
            .collect();
        fresh.extend(audit.into_iter().rev().map(|(ev, time)| {
            let k = ev.event_kind.as_str();
            let prop = k.contains("proposal") || k.contains("owner") || k.contains("attempt");
            LiveActivityRow {
                request_id: None,
                seq: ev.sequence,
                category: if prop { "Proposals" } else { "Lifecycle" },
                source: ev.proposal_id,
                title: ev.event_kind,
                detail: ev.opaque_message,
                outcome: "Logged",
                timestamp_label: chrono::DateTime::parse_from_rfc3339(&time)
                    .map(|ts| {
                        ts.with_timezone(&chrono::Utc)
                            .format("%b %d · %H:%M UTC")
                            .to_string()
                    })
                    .unwrap_or_else(|_| format!("#{}", ev.sequence)),
            }
        }));
        let st = self.apps_ui_mut(cx);
        st.cached_audit_key = Some(key);
        st.cached_audit_rows = fresh.clone();
        Some(fresh)
    }

    pub(super) fn render_live_activity_tab(
        &self,
        ui: &AppsUiState,
        stamp: AppsPostureStamp,
        door_port: u16,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (mode, recent) = (self.break_ui_mode(cx), self.current_door_activity(cx));
        let locked = stamp.locked || self.session.read(cx).locked;
        if locked || (recent.is_none() && mode == BreakUiMode::Normal) {
            self.apps_ui_mut(cx).clear_request_inspection();
            let body = "Unlock Cloak or wait for your session to refresh.";
            return PostureBanner::new(NoticeTone::Neutral, "Activity unavailable")
                .body(body)
                .render(cx)
                .into_any_element();
        }
        // Keep the same search while viewing a route or its receipt.
        let (search_state, search_field) = SearchInput::keyed(
            "apps-activity-search-input",
            "App, action or status",
            stamp.service_generation,
            window,
            cx,
        );
        let compact =
            LayoutTier::from_viewport(window.viewport_size().width, window.rem_size()).is_compact();
        let cloud_hidden = mode == BreakUiMode::Normal
            && (stamp.offline || stamp.effective_profile == SecurityProfile::LocalOnly);
        let routing = || {
            let mut snap = if mode == BreakUiMode::Normal {
                self.service
                    .door_routing_map_snapshot(stamp.service_generation)
                    .ok()?
            } else {
                preview_routing_snapshot(mode, stamp)
            };
            if cloud_hidden {
                snap.active_cooldowns.clear();
                snap.events.retain(|event| {
                    event.transport == DoorTransportKind::Local
                        || event.outcome == DoorRoutingOutcome::Blocked
                });
            }
            Some(snap)
        };
        if let Some(id) = ui.pending_inspect_request_id {
            let snapshot = routing();
            let event = snapshot
                .as_ref()
                .and_then(|s| s.events.iter().find(|e| e.id == id));
            return self.render_privacy_inspector(id, event, cx);
        }
        let view_tabs = SectionTabs::view_choices(
            "act-view",
            &[
                (LiveActivityViewMode::Events, "Events"),
                (LiveActivityViewMode::Routing, "Routing"),
            ],
            ui.activity_view_mode,
            |t, v, cx| t.update_apps_ui(cx, |st| st.activity_view_mode = v),
            cx,
        );
        if ui.activity_view_mode == LiveActivityViewMode::Routing {
            let sub = format!("Recent requests on port {door_port}");
            let header = PageHeader::new("Live Routing Map")
                .compact()
                .subtitle(sub)
                .right(view_tabs)
                .render(cx);
            return v_flex()
                .id("apps-live-activity-surface")
                .size_full()
                .min_w_0()
                .gap_3()
                .child(header)
                .child(self.render_routing_map_view(routing(), cloud_hidden, compact, cx))
                .into_any_element();
        }
        let live_rows = if mode != BreakUiMode::Normal {
            Vec::new()
        } else if let Some(rows) =
            self.load_activity_rows(ui, recent.as_deref().unwrap_or_default(), cx)
        {
            rows
        } else {
            return PostureBanner::new(NoticeTone::Neutral, "Activity unavailable")
                .render(cx)
                .into_any_element();
        };
        let (max_seq, cat) = (
            live_rows.iter().map(|r| r.seq).max().unwrap_or(0),
            ui.activity_filter(),
        );
        let q = search_state.read(cx).value().trim().to_lowercase();
        let rows: Vec<_> = live_rows
            .into_iter()
            .chain(build_extra_activity_rows(mode, max_seq))
            .filter(|r| cat == "All" || r.category == cat)
            .filter(|r| {
                q.is_empty()
                    || [
                        r.title.as_str(),
                        &r.source,
                        &r.detail,
                        r.outcome,
                        r.category,
                        &r.timestamp_label,
                    ]
                    .iter()
                    .any(|text| text.to_lowercase().contains(&q))
            })
            .collect();
        let count = rows.len();
        let choices = SectionTabs::view_choices(
            "act-cat",
            CATS,
            cat,
            |t, c, cx| {
                t.update_apps_ui(cx, |st| st.activity_category_filter = c);
            },
            cx,
        );
        let total = Format::plural(count, "event", "events");
        let sub = format!("{total} on this device · Port {door_port}");
        let header = PageHeader::new("Live activity")
            .subtitle(sub)
            .right(
                UiSurface::row_wrap()
                    .gap_1p5()
                    .child(view_tabs)
                    .child(choices)
                    .child(search_field),
            )
            .render(cx);
        let empty = if q.is_empty() && cat == "All" {
            EmptyState::new(
                "apps-activity-empty",
                "No activity yet",
                "App requests and reviews will appear here.",
            )
        } else {
            EmptyState::new(
                "apps-activity-empty",
                "No matching activity",
                "Try a different app, tool or action.",
            )
            .action(Btn::v_win_act(
                "apps-activity-clear",
                "Clear filters",
                Btn::Secondary,
                move |t, w, cx| {
                    search_state.update(cx, |s, cx| s.set_value("", w, cx));
                    t.update_apps_ui(cx, |st| st.activity_category_filter = "All");
                },
                cx,
            ))
        };
        let scroll = window.use_keyed_state("apps-activity-scroll", cx, |_, _| {
            (
                cat,
                q.clone(),
                gpui_kit::component::VirtualListScrollHandle::new(),
            )
        });
        if scroll.read(cx).0 != cat || scroll.read(cx).1 != q {
            scroll.update(cx, |s, _| {
                *s = (cat, q, gpui_kit::component::VirtualListScrollHandle::new())
            });
        }
        let expanded = ui.activity_detail_seq;
        let list = if count == 0 {
            empty.render(cx).into_any_element()
        } else {
            VirtualList::uniform(
                "apps-activity-virtual",
                cx.entity(),
                (count, 48.0, 560.0),
                Some(&scroll.read(cx).2),
                move |_, ix, _, cx| {
                    render_act_row(&rows[ix], ix, expanded == Some(rows[ix].seq), compact, cx)
                },
                cx,
            )
            .flex_shrink_1()
            .min_h_0()
            .into_any_element()
        };
        v_flex()
            .id("apps-live-activity-surface")
            .min_h_0()
            .size_full()
            .min_w_0()
            .gap_3()
            .child(header)
            .child(list)
            .into_any_element()
    }

    pub(super) fn render_permissions_tab(
        &self,
        ui: &AppsUiState,
        stamp: AppsPostureStamp,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (matrix, reg, mode) = (
            bundled_mcp_matrix(),
            domain_mcp_registry(),
            self.break_ui_mode(cx),
        );
        let normal = mode == BreakUiMode::Normal;
        let grants = if normal {
            ui.perm_grants.clone()
        } else {
            preview_perm_grants(mode, &ui.dismissed_preview_ids)
        };
        let dis = normal && (stamp.locked || ui.slot(Slot::Perm).busy);
        let grant_rows: Vec<_> = grants
            .iter()
            .map(|g| {
                let gid = g.id.to_string();
                let dur = match g.duration {
                    PermissionDuration::Once => "Once",
                    PermissionDuration::OneHour => "1 hour",
                    PermissionDuration::UntilRevoked => "Until revoked",
                };
                let uses = g
                    .remaining_uses
                    .map(|u| format!(" · {} left", Format::plural(u as usize, "use", "uses")))
                    .unwrap_or_default();
                use ContextPermissionScope as S;
                let bud = match g.scope {
                    S::DraftStarfishTx => "Drafts only · No wallet access".into(),
                    S::CheckTacitPay | S::DraftTacitPay => "No wallet access".into(),
                    _ => match g.remaining_inference_budget_micro_usd() {
                        Some(0) => "Budget exhausted ($0.00 left)".into(),
                        Some(rem) => format!("{} remaining", Format::usd_micros(rem)),
                        None => "No spend cap".into(),
                    },
                };
                let scope = g.scope.title();
                let owner = format!("{} · {scope}", g.app_name);
                let revoke = Btn::view(
                    format!("revoke-perm-{gid}"),
                    "Revoke",
                    Btn::Danger,
                    dis,
                    move |t, cx| t.trigger_revoke_grant(gid.clone(), cx),
                    cx,
                )
                .accessibility_label(format!("Revoke {scope} for {}", g.app_name))
                .tooltip(owner.clone());
                div()
                    .id(format!("grant-owner-{}", g.id))
                    .tooltip(UiSurface::hint(owner.clone()))
                    .child(Row::sub(owner, format!("{dur}{uses} · {bud}"), revoke, cx))
                    .into_any_element()
            })
            .collect();
        let blocked = ContextPermissionScope::ALL
            .iter()
            .filter(|s| s.is_hard_blocked())
            .map(|s| s.title())
            .collect::<Vec<_>>();
        let ref_btn = Btn::v_ghost(
            "apps-perm-refresh-btn",
            "Refresh",
            Self::trigger_permissions_refresh,
            cx,
        );
        let title = format!("Context access ({})", grants.len());
        let hdr = PageHeader::new(title)
            .compact()
            .subtitle("Review or revoke what an app can access.")
            .right(ref_btn)
            .render(cx);
        let empty = if stamp.locked {
            "Unlock Cloak to see permissions."
        } else if normal && ui.perm_grants_error.is_some() {
            "Use Refresh to check permissions again."
        } else {
            "No active permissions."
        };
        let matrix_rows = self.mcp_authz_matrix_rows(ui, matrix, reg, cx);
        FormPageBuilder::new("apps-permissions-scroll")
            .gap(16.)
            .standalone(hdr, cx)
            .when_some(store_notice(&ui.perm_grants_error, normal, cx), |b, n| {
                b.standalone(n, cx)
            })
            .bare_section("apps-permission-grants-group", cx)
            .empty_fallback(empty)
            .rows(grant_rows)
            .banner(
                NoticeTone::SecurityOrange,
                "Never granted through context access",
                Some(blocked.join(" · ").into()),
                cx,
            )
            .section_sub(
                "apps-mcp-authz-matrix-group",
                "MCP tool access",
                "These rules set limits. Each app still needs permission.",
                cx,
            )
            .rows(matrix_rows)
            .finish_scroll(cx)
    }

    fn mcp_authz_matrix_rows(
        &self,
        ui: &AppsUiState,
        matrix: &McpMatrixDoc,
        reg: &[DomainMcpDescriptor],
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut rows: Vec<AnyElement> = matrix
            .domains
            .iter()
            .map(|e| {
                let domain = reg.iter().find(|d| matches_reg(&e.domain_id, d));
                let title = domain.map_or_else(
                    || match e.domain_id.as_str() {
                        "core_context" => "Context".to_owned(),
                        "tacit_starfish" => "Tacit".to_owned(),
                        "subagent_delegate" => "Agent tasks".to_owned(),
                        id => id.replace('_', " "),
                    },
                    |d| d.display_name.to_owned(),
                );
                let (exp, dom_id) = (
                    ui.expanded_mcp_domain.as_deref() == Some(e.domain_id.as_str()),
                    e.domain_id.clone(),
                );
                let sub = domain.map_or_else(
                    || "See details for tool rules".to_owned(),
                    |d| {
                        format!(
                            "Read tools · {}     Proposal tools · {}",
                            d.read_tools.len(),
                            d.propose_tools.len()
                        )
                    },
                );
                let btn = Btn::v_ghost(
                    format!("mcp-matrix-exp-{}", e.domain_id),
                    if exp { "Hide" } else { "Details" },
                    move |t, cx| {
                        let d = dom_id.clone();
                        t.update_apps_ui(cx, |st| {
                            let next = (st.expanded_mcp_domain.as_deref() != Some(d.as_str()))
                                .then_some(d);
                            st.expanded_mcp_domain = next;
                        });
                    },
                    cx,
                );
                let ctrl = UiSurface::row_wrap()
                    .child(UiSurface::quiet(
                        format!(
                            "{} listed for remote use",
                            e.explicit_remote_allowlist.len()
                        ),
                        cx,
                    ))
                    .child(btn);
                v_flex()
                    .child(Row::sub(title, sub, ctrl, cx))
                    .when(exp, |el| {
                        let allow = if e.explicit_remote_allowlist.is_empty() {
                            "None".to_owned()
                        } else {
                            e.explicit_remote_allowlist.join(", ")
                        };
                        let note = format!(
                            "{} · {} · {}\nRemote list · {allow}\nReviewed by {}",
                            e.prefixes.join(", "),
                            Format::pick(
                                e.remote_allowed_by_default,
                                "Remote by default",
                                "Remote off by default"
                            ),
                            Format::pick(
                                e.requires_proposal_for_mutations,
                                "Changes require a proposal",
                                "No proposal required"
                            ),
                            e.reviewed_by,
                        );
                        el.child(div().px_3().pb_2().child(UiSurface::quiet(note, cx)))
                    })
                    .into_any_element()
            })
            .collect();
        for extra in reg
            .iter()
            .filter(|d| !matrix.domains.iter().any(|m| matches_reg(&m.domain_id, d)))
        {
            let sub = format!(
                "Read tools · {}     Proposal tools · {}",
                extra.read_tools.len(),
                extra.propose_tools.len()
            );
            rows.push(Row::kv_sub(extra.display_name, sub, "Local only", cx));
        }
        rows
    }
}
