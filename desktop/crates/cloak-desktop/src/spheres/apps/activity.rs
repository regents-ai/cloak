//! Connected Apps -> Live Activity (recent Door requests + SQLite ledger) and Permissions
//! (`permissions/grants.json` + Independently Authoritative MCP Authz Matrix).

use super::break_ui::{LiveActivityRow, build_extra_activity_rows, preview_perm_grants};
use super::state::{
    AppsPostureStamp, AppsUiState, Slot, load_permission_grants_readonly,
    reject_store_and_lock_symlink, store_notice,
};
use crate::integration_shell::PostureRequirement;
use crate::workspace::WorkspaceWindow;
use cloak_core::app_platform::{
    DEFAULT_JOURNAL_MAX_BYTES, DomainMcpDescriptor, domain_mcp_registry, read_bounded_json,
};
use cloak_core::permissions::{ContextPermissionScope, PermissionDuration, PermissionGrant};
use cloak_core::state::ActivityEntryDto;
use cloak_desktop_service::domains::door_gateway::ConnectedActivity;
use cloak_platform::chrome::{AppsSubRoute, CloakDestination};
use cloak_ui_kit::{
    ActionBar, BreakUiMode, Btn, EmptyState, FormPageBuilder, Format, NoticeTone, PageHeader,
    PostureBanner, Row, SearchInput, SectionTabs, StatusPill, ThemeTokens, UiSurface, VirtualList,
};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde::Deserialize;
use std::sync::OnceLock;
use uuid::Uuid;

const MATRIX_JSON: &str = include_str!("../../../../../../reference/mcp-authz-matrix.v1.json");
const NOT_FOUND: &str = "Request not found in recent activity";
const CATS: &[(&str, &str)] = &[
    ("All", "All"),
    ("Firewall", "Firewall"),
    ("MCP", "MCP"),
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
    policy_note: String,
    hard_blocked_scopes: Vec<String>,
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
        _ => "Failed",
    };
    LiveActivityRow {
        request_id: Some(e.id),
        seq: 0,
        category: "Firewall",
        source: cloak_core::redact_diagnostic_text(&e.app_name),
        title: format!("{m}{} · {}", e.endpoint, e.stage),
        detail: format!("HTTP {} · {} ms", e.status_code, e.duration_ms),
        outcome,
        timestamp_label: e.timestamp.to_rfc3339(),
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
                timestamp_label: e.timestamp.to_rfc3339(),
            }
        }
    }
}

fn render_act_row(r: &LiveActivityRow, ix: usize, cx: &mut Context<WorkspaceWindow>) -> AnyElement {
    let tone = match r.outcome {
        "Allowed" | "Scrubbed" => NoticeTone::LiveGreen,
        "Blocked" | "Denied" | "Failed" => NoticeTone::ErrorRed,
        "Revoked" => NoticeTone::SecurityOrange,
        _ => NoticeTone::Neutral,
    };
    let right = h_flex()
        .gap_2()
        .items_center()
        .child(StatusPill::label(r.outcome, tone, cx))
        .when(r.request_id.is_none(), |el| {
            let ts = UiSurface::quiet(r.timestamp_label.clone(), cx);
            el.child(ts.font_features(ThemeTokens::tabular_nums()))
        });
    let id_el = r
        .request_id
        .map_or_else(|| ("apps-act-row", ix).into(), ElementId::Uuid);
    let title = format!("[{}] {}", r.category, Format::end_truncate(&r.title, 60));
    let sub = format!(
        "{} · {}",
        Format::end_truncate(&r.source, 32),
        Format::end_truncate(&r.detail, 52)
    );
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
    let lbl = format!("Inspect request from {} · {}", r.source, r.title);
    item.role(Role::Button)
        .aria_label(lbl)
        .tab_index(0)
        .cursor_pointer()
        .hover(|s| s.bg(cx.theme().accent))
        .focus_visible(|s| s.bg(cx.theme().accent))
        .on_click(cx.listener(move |t, _, w, cx| t.inspect_door_request(id, &[], w, cx)))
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

    pub fn inspect_door_request(
        &mut self,
        id: Uuid,
        _recent: &[ActivityEntryDto],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_review.is_some() {
            self.close_review(window, cx);
        }
        let dest = CloakDestination::Apps {
            sub: AppsSubRoute::LiveActivity,
        };
        self.navigate_destination(dest, window, cx);
        if self.current_door_activity(cx).is_some() {
            self.update_apps_ui(cx, |st| st.pending_inspect_request_id = Some(id));
        }
    }

    fn render_inspected(
        &self,
        id: Uuid,
        recent: &[ActivityEntryDto],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let req = recent.iter().find(|r| r.id == id);
        self.apps_ui_mut(cx).selected_item_id = req.map(|_| id.to_string());
        let detail = match req.map(door_row) {
            Some(r) => {
                let desc = format!(
                    "{} · {} · {} · {}",
                    r.source, r.title, r.detail, r.timestamp_label
                );
                let rows = [
                    Row::kv_sub(r.source, r.title, r.detail, cx),
                    Row::kv_sub("Request", id.to_string(), r.timestamp_label, cx),
                ];
                UiSurface::group_rows("apps-inspected-request", rows, cx)
                    .role(Role::Group)
                    .aria_label(format!("Request {id}"))
                    .aria_description(desc)
                    .test_support()
                    .into_any_element()
            }
            None => PostureBanner::new(NoticeTone::Neutral, NOT_FOUND)
                .body("Return to Live Activity to see the latest requests.")
                .render(cx)
                .id("apps-missing-request")
                .role(Role::Status)
                .aria_label(NOT_FOUND)
                .test_support()
                .into_any_element(),
        };
        let back = Btn::v_ghost(
            "apps-show-all-activity",
            "Back to Live Activity",
            |t, cx| {
                t.update_apps_ui(cx, AppsUiState::clear_request_inspection);
            },
            cx,
        );
        v_flex()
            .gap_3()
            .child(detail)
            .child(back)
            .into_any_element()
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
            sess.cursor_seq,
            recent.first().map(|r| r.id),
            cloak_core::file_stamp(&audit),
        );
        if ui.cached_audit_key == Some(key) {
            return Some(ui.cached_audit_rows.clone());
        }
        let g = sess.service_generation;
        let snap = self
            .service
            .snapshot()
            .ok()
            .filter(|s| !s.locked && s.service_generation == g)?;
        let mut fresh: Vec<_> = self
            .service
            .list_unified_activity(g)
            .ok()?
            .into_iter()
            .map(activity_row)
            .collect();
        fresh.extend(snap.recent_audit.into_iter().rev().map(|ev| {
            let k = ev.event_kind.as_str();
            let prop = k.contains("proposal") || k.contains("owner") || k.contains("attempt");
            LiveActivityRow {
                request_id: None,
                seq: ev.sequence,
                category: if prop { "Proposals" } else { "Lifecycle" },
                source: format!("SQLite Ledger · {}", ev.proposal_id),
                title: ev.event_kind,
                detail: ev.opaque_message,
                outcome: "Logged",
                timestamp_label: format!("seq #{}", ev.sequence),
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
        if recent.is_none() {
            self.apps_ui_mut(cx).clear_request_inspection();
            if mode == BreakUiMode::Normal || self.session.read(cx).locked {
                let body = "Unlock Cloak or wait for your session to refresh.";
                return PostureBanner::new(NoticeTone::Neutral, "Activity unavailable")
                    .body(body)
                    .render(cx)
                    .into_any_element();
            }
        }
        let recent = recent.unwrap_or_default();
        if let Some(id) = ui.pending_inspect_request_id
            && mode == BreakUiMode::Normal
        {
            return self.render_inspected(id, &recent, cx);
        }
        let live_rows = if mode != BreakUiMode::Normal {
            Vec::new()
        } else if let Some(rows) = self.load_activity_rows(ui, &recent, cx) {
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
        let (search_state, search_field) = SearchInput::keyed(
            "apps-activity-search-input",
            "Filter events by app, tool, or action...",
            stamp.service_generation,
            window,
            cx,
        );
        let q = search_state.read(cx).value().trim().to_ascii_lowercase();
        let rows: Vec<_> = live_rows
            .into_iter()
            .chain(build_extra_activity_rows(mode, max_seq))
            .filter(|r| {
                let cat_ok = cat == "All" || r.category == cat;
                let hay = [r.title.as_str(), r.source.as_str(), r.detail.as_str()];
                cat_ok && (q.is_empty() || hay.iter().any(|s| s.to_ascii_lowercase().contains(&q)))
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
        let title = format!(
            "Live Activity ({})",
            Format::plural(count, "event", "events")
        );
        let sub = format!("Recorded activity on this device · Cloak Door port {door_port}");
        let header = PageHeader::new(title)
            .compact()
            .subtitle(sub)
            .right(Btn::pair(choices, search_field))
            .render(cx);
        let empty = EmptyState::new(
            "apps-activity-empty",
            "No matching activity events",
            "Clear filters or trigger a Connected App or review action to record events.",
        );
        let list = VirtualList::uniform_or_empty(
            "apps-activity-virtual",
            cx.entity(),
            (count, 48.0, 560.0),
            None,
            empty,
            move |_, ix, _, cx| render_act_row(&rows[ix], ix, cx),
            cx,
        );
        v_flex()
            .id("apps-live-activity-surface")
            .size_full()
            .min_w_0()
            .gap_3()
            .child(header)
            .child(list)
            .into_any_element()
    }

    pub(crate) fn render_live_context_prompt_banner(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.session.read(cx).locked || self.is_any_break_ui_active(cx) {
            return None;
        }
        let prompt = self.service.active_context_permission_prompt()?;
        let pid = prompt.prompt_id;
        let mut mk = |id, lbl, k, ok, dur| {
            Btn::view(
                id,
                lbl,
                k,
                false,
                move |t, cx| {
                    t.service.respond_context_permission_prompt(pid, ok, dur);
                    t.trigger_permissions_refresh(cx);
                    cx.notify();
                },
                cx,
            )
        };
        let bar = ActionBar::new("ctx-perm-actions")
            .primary(mk(
                "ctx-perm-once",
                "Allow Once",
                Btn::Primary,
                true,
                Some(PermissionDuration::Once),
            ))
            .secondary(mk(
                "ctx-perm-hour",
                "Allow 1h",
                Btn::Ghost,
                true,
                Some(PermissionDuration::OneHour),
            ))
            .secondary(mk(
                "ctx-perm-always",
                "Allow Always",
                Btn::Ghost,
                true,
                Some(PermissionDuration::UntilRevoked),
            ))
            .danger(mk("ctx-perm-deny", "Deny", Btn::Danger, false, None))
            .render(cx);
        let title = format!(
            "Permission requested · {} → {}",
            Format::end_truncate(&prompt.app_name, 28),
            prompt.scope_title
        );
        let note = PostureBanner::new(NoticeTone::SecurityOrange, title)
            .body(Format::end_truncate(&prompt.detail, 140))
            .action(bar)
            .render(cx);
        Some(
            div()
                .id("live-context-permission-prompt")
                .px_3()
                .pt_2()
                .child(note)
                .into_any_element(),
        )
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
                let bud = match g.remaining_inference_budget_micro_usd() {
                    Some(0) => "Budget exhausted ($0.00 left)".into(),
                    Some(rem) => format!("{} remaining", Format::usd_micros(rem)),
                    None => "No spend cap".into(),
                };
                let title = format!(
                    "{} · {}",
                    Format::end_truncate(&g.app_name, 34),
                    g.scope.title()
                );
                let act = (format!("revoke-perm-{gid}"), "Revoke", Btn::Danger, dis);
                Row::view_action(
                    title,
                    format!("{dur}{uses} · {bud}"),
                    act,
                    move |t, cx| t.trigger_revoke_grant(gid.clone(), cx),
                    cx,
                )
            })
            .collect();
        let blocked = ContextPermissionScope::ALL
            .iter()
            .filter(|s| s.is_hard_blocked())
            .map(|s| s.title())
            .collect::<Vec<_>>()
            .join(" · ");
        let ref_btn = Btn::v_ghost(
            "apps-perm-refresh-btn",
            "Refresh",
            Self::trigger_permissions_refresh,
            cx,
        );
        let title = format!(
            "Context Permission Grants ({})",
            Format::plural(grants.len(), "grant", "grants")
        );
        let sub = "Scoped, revocable context grants persisted in permissions/grants.json; hard-blocked scopes can never be granted.";
        let hdr = PageHeader::new(title)
            .compact()
            .subtitle(sub)
            .right(ref_btn)
            .render(cx);
        let mat_title = format!(
            "MCP Authorization Matrix ({} matrix rows · {} live domains)",
            matrix.domains.len(),
            reg.len()
        );
        let blk_title = format!(
            "Permanently Hard-Blocked Scopes ({})",
            matrix.hard_blocked_scopes.len()
        );
        let matrix_rows = self.mcp_authz_matrix_rows(ui, matrix, reg, cx);
        FormPageBuilder::new("apps-permissions-scroll")
            .gap(16.)
            .standalone(hdr, cx)
            .when_some(store_notice(&ui.perm_grants_error, normal, cx), |b, n| {
                b.standalone(n, cx)
            })
            .bare_section("apps-permission-grants-group", cx)
            .empty_fallback("No active Context Permission grants. Apps will prompt on next access.")
            .rows(grant_rows)
            .banner(
                NoticeTone::SecurityOrange,
                blk_title,
                Some(blocked.into()),
                cx,
            )
            .section_sub(
                "apps-mcp-authz-matrix-group",
                mat_title,
                matrix.policy_note.clone(),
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
                let (rc, pc) = reg.iter().find(|d| matches_reg(&e.domain_id, d)).map_or_else(
                    || {
                        let w = e.explicit_remote_allowlist.iter().filter(|t| t.contains("_write_") || t.contains("_propose_")).count();
                        (e.explicit_remote_allowlist.len().saturating_sub(w), w)
                    },
                    |d| (d.read_tools.len(), d.propose_tools.len()),
                );
                let (exp, dom_id) = (ui.expanded_mcp_domain.as_deref() == Some(e.domain_id.as_str()), e.domain_id.clone());
                let p_req = if e.requires_proposal_for_mutations { "Yes" } else { "No" };
                let r_def = if e.remote_allowed_by_default { "true" } else { "false (explicit allowlist only)" };
                let sub = format!("Read-only: {rc} · Mutating/Propose: {pc} · Proposal required: {p_req} · Remote default: {r_def}");
                let btn = Btn::v_ghost(format!("mcp-matrix-exp-{}", e.domain_id), if exp { "Hide" } else { "Details" }, move |t, cx| {
                    let d = dom_id.clone();
                    t.update_apps_ui(cx, |st| {
                        let next = (st.expanded_mcp_domain.as_deref() != Some(d.as_str())).then_some(d);
                        st.expanded_mcp_domain = next;
                    });
                }, cx);
                let ctrl = UiSurface::row_wrap()
                    .child(UiSurface::quiet(format!("{} remote allowed", e.explicit_remote_allowlist.len()), cx))
                    .child(btn);
                v_flex()
                    .child(Row::sub(format!("{} ({})", e.domain_id, e.prefixes.join(", ")), sub, ctrl, cx))
                    .when(exp, |el| {
                        let allow = if e.explicit_remote_allowlist.is_empty() {
                            "None (local localhost MCP only)".to_owned()
                        } else {
                            e.explicit_remote_allowlist.join(", ")
                        };
                        let note = format!("Reviewed by: {} · Explicit remote allowlist: {allow}", e.reviewed_by);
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
                "Read-only: {} · Mutating/Propose: {} · Remote default: false (local localhost only)",
                extra.read_tools.len(),
                extra.propose_tools.len()
            );
            rows.push(Row::kv_sub(
                format!("{} (live registry)", extra.domain_id),
                sub,
                "0 remote allowed",
                cx,
            ));
        }
        rows
    }
}
