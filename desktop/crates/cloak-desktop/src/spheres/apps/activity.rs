//! Connected Apps -> Live Activity (recent Door requests + SQLite ledger) and Permissions
//! (`permissions/grants.json` + Independently Authoritative MCP Authz Matrix).

use super::break_ui::{LiveActivityRow, build_extra_activity_rows, preview_perm_grants};
use super::state::{
    AppsPostureStamp, AppsSphereGlobal, AppsUiState, Slot, load_permission_grants_readonly,
    reject_store_and_lock_symlink, store_notice,
};
use crate::integration_shell::{PostureRequirement, spawn_bg_guarded};
use crate::workspace::WorkspaceWindow;
use cloak_core::app_platform::{
    DEFAULT_JOURNAL_MAX_BYTES, DomainMcpDescriptor, domain_mcp_registry, read_bounded_json,
};
use cloak_core::permissions::{ContextPermissionScope, PermissionDuration, PermissionGrant};
use cloak_core::state::ActivityEntryDto;
use cloak_desktop_service::domains::door_gateway::ConnectedActivity;
use cloak_platform::chrome::{AppsSubRoute, CloakDestination};
use cloak_ui_kit::{
    BreakUiMode, Btn, FormPageBuilder, Format, NoticeTone, PageHeader, PostureBanner, Row,
    SearchInput, SectionTabs, StatusPill, ThemeTokens, UiSurface, VirtualList, act_btn, banner,
    end_truncate, row_wrap,
};
use gpui_kit::component::{ActiveTheme as _, h_flex, input::InputEvent, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde::Deserialize;
use std::sync::OnceLock;
use uuid::Uuid;

const BUNDLED_MCP_AUTHZ_MATRIX_JSON: &str =
    include_str!("../../../../../../reference/mcp-authz-matrix.v1.json");
const REQUEST_NOT_FOUND: &str = "Request not found in recent activity";
const ACTIVITY_CATS: &[(&str, &str)] = &[
    ("All", "All"),
    ("Firewall", "Firewall"),
    ("MCP", "MCP"),
    ("Proposals", "Proposals"),
    ("Lifecycle", "Lifecycle"),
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
    MATRIX.get_or_init(|| {
        serde_json::from_str(BUNDLED_MCP_AUTHZ_MATRIX_JSON)
            .expect("reference/mcp-authz-matrix.v1.json valid")
    })
}

fn matches_registry_domain(matrix_id: &str, reg: &DomainMcpDescriptor) -> bool {
    reg.domain_id == matrix_id
        || matches!(
            (matrix_id, reg.domain_id),
            ("science_bio_mol", "science")
                | ("agent_home_packs", "agent_home")
                | ("regents_work", "regents")
        )
}

fn activity_row(event: ConnectedActivity) -> LiveActivityRow {
    match event {
        ConnectedActivity::Request(entry) => door_activity_row(&entry),
        ConnectedActivity::Permission(entry) => LiveActivityRow {
            request_id: None,
            seq: 0,
            category: "Permissions",
            source: entry.app_name,
            title: entry.scope.title().into(),
            detail: entry.detail,
            outcome: match entry.decision.as_str() {
                "allowed" => "Allowed",
                "denied" => "Denied",
                "hard_blocked" => "Blocked",
                "revoked" => "Revoked",
                _ => "Logged",
            },
            timestamp_label: entry.timestamp.to_rfc3339(),
        },
    }
}

fn door_activity_row(entry: &ActivityEntryDto) -> LiveActivityRow {
    let method = match entry.endpoint.as_str() {
        "/v1/chat/completions"
        | "/v1/completions"
        | "/v1/messages"
        | "/v1/responses"
        | "/v1/embeddings"
        | "/v1/decisions"
        | "/v1/systemone" => "POST ",
        _ => "",
    };
    LiveActivityRow {
        request_id: Some(entry.id),
        seq: 0,
        category: "Firewall",
        source: cloak_core::redact_diagnostic_text(&entry.app_name),
        title: format!("{method}{} · {}", entry.endpoint, entry.stage),
        detail: format!("HTTP {} · {} ms", entry.status_code, entry.duration_ms),
        outcome: match entry.stage.as_str() {
            "answered" if entry.shielded_count > 0 => "Scrubbed",
            "answered" => "Allowed",
            "blocked" => "Blocked",
            _ => "Failed",
        },
        timestamp_label: entry.timestamp.to_rfc3339(),
    }
}

fn render_activity_row(
    row: &LiveActivityRow,
    ix: usize,
    cx: &mut Context<WorkspaceWindow>,
) -> AnyElement {
    let tone = match row.outcome {
        "Allowed" | "Scrubbed" => NoticeTone::LiveGreen,
        "Blocked" | "Denied" | "Failed" => NoticeTone::ErrorRed,
        "Revoked" => NoticeTone::SecurityOrange,
        _ => NoticeTone::Neutral,
    };
    let right = h_flex()
        .gap_2()
        .items_center()
        .child(StatusPill::label(row.outcome, tone, cx))
        .when(row.request_id.is_none(), |el| {
            el.child(
                UiSurface::quiet(row.timestamp_label.clone(), cx)
                    .font_features(ThemeTokens::tabular_nums()),
            )
        });
    let item = VirtualList::row(
        row.request_id
            .map_or_else(|| ("apps-act-row", ix).into(), ElementId::Uuid),
        48.0,
        cx.theme().border,
        format!(
            "[{}] {}",
            row.category,
            Format::end_truncate(&row.title, 60)
        ),
        Some(
            format!(
                "{} · {}",
                Format::end_truncate(&row.source, 32),
                Format::end_truncate(&row.detail, 52)
            )
            .into(),
        ),
        right,
        cx,
    );
    let Some(id) = row.request_id else {
        return item.into_any_element();
    };
    item.role(Role::Button)
        .aria_label(format!(
            "Inspect request from {} · {}",
            row.source, row.title
        ))
        .tab_index(0)
        .cursor_pointer()
        .hover(|s| s.bg(cx.theme().accent))
        .focus_visible(|s| s.bg(cx.theme().accent))
        .on_click(
            cx.listener(move |this, _, window, cx| this.inspect_door_request(id, &[], window, cx)),
        )
        .test_support()
        .into_any_element()
}

impl WorkspaceWindow {
    pub(super) fn trigger_permissions_refresh(&self, cx: &mut Context<Self>) {
        let sess = self.session.read(cx);
        if sess.locked {
            return;
        }
        let start_gen = sess.service_generation;
        let Some(my_seq) = self.apps_ui_mut(cx).slot_mut(Slot::Perm).refresh_seq() else {
            return;
        };
        let data_dir = self.service.data_dir();
        spawn_bg_guarded(
            cx,
            move || load_permission_grants_readonly(&data_dir),
            move |this, cx| {
                this.apps_session_current(start_gen, cx)
                    && this
                        .apps_ui(cx)
                        .is_some_and(|st| st.slot(Slot::Perm).is_ready(Some(my_seq)))
            },
            move |this, (grants, err), cx| {
                this.update_apps_ui(cx, |st| {
                    st.perm_grants = grants;
                    st.perm_grants_error = err;
                });
            },
        );
    }

    fn trigger_revoke_permission_grant(&self, grant_id: String, cx: &mut Context<Self>) {
        if self.is_any_break_ui_active(cx) {
            return self.update_apps_ui(cx, |st| {
                st.dismissed_preview_ids.insert(grant_id);
            });
        }
        let Ok(uuid) = Uuid::parse_str(&grant_id) else {
            return self.update_apps_ui(cx, |st| {
                st.set_notice(NoticeTone::SecurityOrange, "Invalid permission grant ID.");
            });
        };
        let svc = self.service.clone();
        self.run_apps_op(
            Slot::Perm,
            PostureRequirement::UnlockedLocal,
            "revoking a permission grant",
            move |dir, _, _, _| {
                let perms = dir.join("permissions");
                let res = (|| -> Result<bool, String> {
                    reject_store_and_lock_symlink(
                        &perms.join("grants.json"),
                        "permission grant store",
                    )?;
                    reject_store_and_lock_symlink(
                        &perms.join("audit.json"),
                        "permission audit store",
                    )?;
                    read_bounded_json::<Vec<PermissionGrant>>(
                        &perms.join("grants.json"),
                        DEFAULT_JOURNAL_MAX_BYTES,
                    )
                    .map_err(|e| {
                        format!(
                            "Permission grant store is unreadable or corrupted (left intact): {e}"
                        )
                    })?;
                    svc.revoke_context_permission_grant(uuid)
                })();
                (res, load_permission_grants_readonly(dir))
            },
            |st, (res, (grants, err))| {
                st.perm_grants = grants;
                st.perm_grants_error = err;
                match res {
                    Ok(revoked) => st.set_notice(
                        NoticeTone::InfoBlue,
                        Format::pick(
                            revoked,
                            "Revoked permission grant in permissions/grants.json.",
                            "Permission grant was already revoked or expired.",
                        ),
                    ),
                    Err(msg) => st.set_notice(NoticeTone::SecurityOrange, msg),
                }
            },
            cx,
        );
    }

    fn current_door_activity(&self, cx: &App) -> Option<Vec<ActivityEntryDto>> {
        let session = self.session.read(cx);
        (!session.locked && !self.is_any_break_ui_active(cx))
            .then(|| {
                self.service
                    .door_recent_activity(session.service_generation)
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
        self.navigate_destination(
            CloakDestination::Apps {
                sub: AppsSubRoute::LiveActivity,
            },
            window,
            cx,
        );
        if self.current_door_activity(cx).is_some() {
            self.update_apps_ui(cx, |st| st.pending_inspect_request_id = Some(id));
        }
    }

    pub(super) fn render_live_activity_tab(
        &self,
        ui: &AppsUiState,
        door_port: u16,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let break_mode = self.break_ui_mode(cx);
        let recent = self.current_door_activity(cx);
        if recent.is_none() {
            self.apps_ui_mut(cx).clear_request_inspection();
            if break_mode == BreakUiMode::Normal || self.session.read(cx).locked {
                return PostureBanner::new(NoticeTone::Neutral, "Activity unavailable")
                    .body("Unlock Cloak or wait for your session to refresh.")
                    .render(cx)
                    .into_any_element();
            }
        }
        let recent = recent.unwrap_or_default();
        if let Some(id) = ui.pending_inspect_request_id
            && break_mode == BreakUiMode::Normal
        {
            let request = recent.iter().find(|r| r.id == id);
            self.apps_ui_mut(cx).selected_item_id = request.map(|_| id.to_string());
            let detail = match request.map(door_activity_row) {
                Some(r) => UiSurface::group_rows(
                    "apps-inspected-request",
                    [
                        Row::kv_sub(r.source.clone(), r.title.clone(), r.detail.clone(), cx),
                        Row::kv_sub("Request", id.to_string(), r.timestamp_label.clone(), cx),
                    ],
                    cx,
                )
                .role(Role::Group)
                .aria_label(format!("Request {id}"))
                .aria_description(format!(
                    "{} · {} · {} · {}",
                    r.source, r.title, r.detail, r.timestamp_label
                ))
                .test_support()
                .into_any_element(),
                None => PostureBanner::new(NoticeTone::Neutral, REQUEST_NOT_FOUND)
                    .body("Return to Live Activity to see the latest requests.")
                    .render(cx)
                    .id("apps-missing-request")
                    .role(Role::Status)
                    .aria_label(REQUEST_NOT_FOUND)
                    .test_support()
                    .into_any_element(),
            };
            return v_flex()
                .gap_3()
                .child(detail)
                .child(Btn::v_ghost(
                    "apps-show-all-activity",
                    "Back to Live Activity",
                    |this, cx| this.update_apps_ui(cx, AppsUiState::clear_request_inspection),
                    cx,
                ))
                .into_any_element();
        }
        let session = self.session.read(cx);
        let audit_key = (
            session.cursor_seq,
            recent.first().map(|r| r.id),
            cloak_core::file_stamp(&self.service.data_dir().join("permissions/audit.json")),
        );
        let live_audit_rows = if break_mode != BreakUiMode::Normal {
            Vec::new()
        } else if ui.cached_audit_key == Some(audit_key) {
            ui.cached_audit_rows.clone()
        } else {
            let gen_id = session.service_generation;
            let snap = self
                .service
                .snapshot()
                .ok()
                .filter(|s| !s.locked && s.service_generation == gen_id);
            let (Some(snap), Ok(events)) = (snap, self.service.list_unified_activity(gen_id))
            else {
                return PostureBanner::new(NoticeTone::Neutral, "Activity unavailable")
                    .maybe_body(None)
                    .render(cx)
                    .into_any_element();
            };
            let mut fresh: Vec<_> = events.into_iter().map(activity_row).collect();
            fresh.extend(
                snap.recent_audit
                    .into_iter()
                    .rev()
                    .map(|ev| LiveActivityRow {
                        request_id: None,
                        seq: ev.sequence,
                        category: Format::pick(
                            ev.event_kind.contains("proposal")
                                || ev.event_kind.contains("owner")
                                || ev.event_kind.contains("attempt"),
                            "Proposals",
                            "Lifecycle",
                        ),
                        source: format!("SQLite Ledger · {}", ev.proposal_id),
                        title: ev.event_kind,
                        detail: ev.opaque_message,
                        outcome: "Logged",
                        timestamp_label: format!("seq #{}", ev.sequence),
                    }),
            );
            let st = self.apps_ui_mut(cx);
            st.cached_audit_key = Some(audit_key);
            st.cached_audit_rows = fresh.clone();
            fresh
        };

        let (max_seq, cat) = (
            live_audit_rows.iter().map(|r| r.seq).max().unwrap_or(0),
            ui.activity_filter(),
        );
        let q = ui
            .activity_search_input
            .as_ref()
            .map(|inp| inp.read(cx).value().to_string())
            .unwrap_or_else(|| ui.activity_search_query.clone())
            .trim()
            .to_ascii_lowercase();
        let rows: Vec<_> = live_audit_rows
            .into_iter()
            .chain(build_extra_activity_rows(break_mode, max_seq))
            .filter(|r| {
                (cat == "All" || r.category == cat)
                    && (q.is_empty()
                        || [r.title.as_str(), r.source.as_str(), r.detail.as_str()]
                            .iter()
                            .any(|s| s.to_ascii_lowercase().contains(&q)))
            })
            .collect();
        let count = rows.len();

        let filters = Btn::pair(
            SectionTabs::view_choices(
                "act-cat",
                ACTIVITY_CATS,
                cat,
                |this, c, cx| this.update_apps_ui(cx, |st| st.activity_category_filter = c),
                cx,
            ),
            Btn::act(
                "act-open-search-btn",
                Format::pick(
                    ui.activity_search_input.is_some(),
                    "Focus Filter",
                    "Filter text…",
                ),
                Btn::Ghost,
                cx.listener(|this, _, window, cx| {
                    AppsSphereGlobal::ensure_window_eviction(&this.window_id, window, cx);
                    let inp = this
                        .apps_ui_mut(cx)
                        .activity_search_input
                        .clone()
                        .unwrap_or_else(|| {
                            let i = cx.new(|cx| {
                                cloak_ui_kit::InputCap::capped_input(
                                    window,
                                    cx,
                                    "Filter events by app, tool, or action...",
                                    256,
                                )
                            });
                            let win_id = this.window_id.clone();
                            let sub = cx.subscribe(&i, move |_, state, ev: &InputEvent, cx| {
                                if matches!(ev, InputEvent::Change) {
                                    cx.default_global::<AppsSphereGlobal>()
                                        .0
                                        .entry_mut(&win_id)
                                        .activity_search_query = state.read(cx).value().to_string();
                                    cx.notify();
                                }
                            });
                            let g = &mut cx.default_global::<AppsSphereGlobal>().0;
                            g.entry_mut(&this.window_id).activity_search_input = Some(i.clone());
                            g.add_subscription(&this.window_id, sub);
                            i
                        });
                    window.focus(&inp.focus_handle(cx), cx);
                    cx.notify();
                }),
            ),
        )
        .gap_1()
        .into_any_element();

        v_flex()
            .id("apps-live-activity-surface")
            .size_full()
            .min_w_0()
            .gap_3()
            .child(
                PageHeader::new(format!(
                    "Live Activity ({})",
                    Format::plural(count, "event", "events")
                ))
                .compact()
                .subtitle(format!(
                    "Recorded activity on this device · Cloak Door port {door_port}"
                ))
                .right(filters)
                .render(cx),
            )
            .when_some(ui.activity_search_input.clone(), |el, inp| {
                el.child(SearchInput::field(
                    "apps-activity-search-input",
                    &inp,
                    None,
                    cx,
                ))
            })
            .child(VirtualList::or_empty(
                count == 0,
                "No matching activity events",
                "Clear filters or trigger a Connected App or review action to record events.",
                cx,
                |cx| {
                    VirtualList::flex(
                        "apps-activity-virtual-frame",
                        260.0,
                        uniform_list(
                            "apps-activity-uniform-list",
                            count,
                            cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                                range
                                    .map(|ix| render_activity_row(&rows[ix], ix, cx))
                                    .collect()
                            }),
                        )
                        .size_full(),
                        cx,
                    )
                },
            ))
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
        let respond = |id: &'static str,
                       label: &'static str,
                       kind: Btn,
                       allowed: bool,
                       duration: Option<PermissionDuration>| {
            act_btn(
                id,
                label,
                kind,
                cx.listener(move |this, _, _, cx| {
                    this.service
                        .respond_context_permission_prompt(pid, allowed, duration);
                    this.trigger_permissions_refresh(cx);
                    cx.notify();
                }),
            )
        };
        let bar = row_wrap()
            .child(respond(
                "ctx-perm-once",
                "Allow Once",
                Btn::Primary,
                true,
                Some(PermissionDuration::Once),
            ))
            .child(respond(
                "ctx-perm-hour",
                "Allow 1h",
                Btn::Ghost,
                true,
                Some(PermissionDuration::OneHour),
            ))
            .child(respond(
                "ctx-perm-always",
                "Allow Always",
                Btn::Ghost,
                true,
                Some(PermissionDuration::UntilRevoked),
            ))
            .child(respond("ctx-perm-deny", "Deny", Btn::Danger, false, None));
        let title = format!(
            "Permission requested · {} → {}",
            end_truncate(&prompt.app_name, 28),
            prompt.scope_title
        );
        let note = banner(
            NoticeTone::SecurityOrange,
            title,
            end_truncate(&prompt.detail, 140),
            cx,
        );
        Some(
            div()
                .id("live-context-permission-prompt")
                .px_3()
                .pt_2()
                .child(v_flex().gap_1().child(note).child(bar))
                .into_any_element(),
        )
    }

    pub(super) fn render_permissions_tab(
        &self,
        ui: &AppsUiState,
        stamp: AppsPostureStamp,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (matrix, registry, break_mode) = (
            bundled_mcp_matrix(),
            domain_mcp_registry(),
            self.break_ui_mode(cx),
        );
        let grants = if break_mode == BreakUiMode::Normal {
            ui.perm_grants.clone()
        } else {
            preview_perm_grants(break_mode, &ui.dismissed_preview_ids)
        };
        let disable_revoke =
            break_mode == BreakUiMode::Normal && (stamp.locked || ui.slot(Slot::Perm).busy);
        let grant_rows: Vec<AnyElement> = grants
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
                let budget = match g.remaining_inference_budget_micro_usd() {
                    Some(0) => "Budget exhausted ($0.00 left)".into(),
                    Some(rem) => format!("{} remaining", Format::usd_micros(rem)),
                    None => "No spend cap".into(),
                };
                Row::action(
                    format!(
                        "{} · {}",
                        Format::end_truncate(&g.app_name, 34),
                        g.scope.title()
                    ),
                    format!("{dur}{uses} · {budget}"),
                    (
                        format!("revoke-perm-{gid}"),
                        "Revoke",
                        Btn::Danger,
                        disable_revoke,
                    ),
                    cx.listener(move |this, _, _, cx| {
                        this.trigger_revoke_permission_grant(gid.clone(), cx)
                    }),
                    cx,
                )
            })
            .collect();

        let blocked_list = ContextPermissionScope::ALL
            .iter()
            .filter(|s| s.is_hard_blocked())
            .map(|s| s.title())
            .collect::<Vec<_>>()
            .join(" · ");
        FormPageBuilder::new("apps-permissions-scroll")
            .gap(16.)
            .standalone(
                PageHeader::new(format!(
                    "Context Permission Grants ({})",
                    Format::plural(grants.len(), "grant", "grants")
                ))
                .compact()
                .subtitle(
                    "Scoped, revocable context grants persisted in permissions/grants.json; \
                     hard-blocked scopes can never be granted.",
                )
                .right(Btn::v_ghost(
                    "apps-perm-refresh-btn",
                    "Refresh",
                    |this, cx| this.trigger_permissions_refresh(cx),
                    cx,
                ))
                .render(cx),
                cx,
            )
            .when_some(
                store_notice(&ui.perm_grants_error, break_mode == BreakUiMode::Normal, cx),
                |b, notice| b.standalone(notice, cx),
            )
            .bare_section("apps-permission-grants-group", cx)
            .empty_fallback("No active Context Permission grants. Apps will prompt on next access.")
            .rows(grant_rows)
            .banner(
                NoticeTone::SecurityOrange,
                format!(
                    "Permanently Hard-Blocked Scopes ({})",
                    matrix.hard_blocked_scopes.len()
                ),
                Some(blocked_list.into()),
                cx,
            )
            .section_sub(
                "apps-mcp-authz-matrix-group",
                format!(
                    "MCP Authorization Matrix ({} matrix rows · {} live domains)",
                    matrix.domains.len(),
                    registry.len()
                ),
                matrix.policy_note.clone(),
                cx,
            )
            .rows(self.mcp_authz_matrix_rows(ui, matrix, registry, cx))
            .finish_scroll(cx)
    }

    fn mcp_authz_matrix_rows(
        &self,
        ui: &AppsUiState,
        matrix: &McpMatrixDoc,
        registry: &[DomainMcpDescriptor],
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut rows: Vec<AnyElement> = matrix
            .domains
            .iter()
            .map(|entry| {
                let (read_cnt, propose_cnt) = registry
                    .iter()
                    .find(|d| matches_registry_domain(&entry.domain_id, d))
                    .map_or_else(
                        || {
                            let w = entry
                                .explicit_remote_allowlist
                                .iter()
                                .filter(|t| t.contains("_write_") || t.contains("_propose_"))
                                .count();
                            (entry.explicit_remote_allowlist.len().saturating_sub(w), w)
                        },
                        |d| (d.read_tools.len(), d.propose_tools.len()),
                    );
                let expanded = ui.expanded_mcp_domain.as_deref() == Some(entry.domain_id.as_str());
                let dom_id = entry.domain_id.clone();
                v_flex()
                    .child(Row::custom(
                        format!("{} ({})", entry.domain_id, entry.prefixes.join(", ")),
                        Some(
                            format!(
                                "Read-only: {read_cnt} · Mutating/Propose: {propose_cnt} · \
                                 Proposal required: {} · Remote default: {}",
                                Format::pick(entry.requires_proposal_for_mutations, "Yes", "No"),
                                Format::pick(
                                    entry.remote_allowed_by_default,
                                    "true",
                                    "false (explicit allowlist only)"
                                ),
                            )
                            .into(),
                        ),
                        UiSurface::row_wrap()
                            .child(UiSurface::quiet(
                                format!("{} remote allowed", entry.explicit_remote_allowlist.len()),
                                cx,
                            ))
                            .child(Btn::v_ghost(
                                format!("mcp-matrix-exp-{}", entry.domain_id),
                                Format::pick(expanded, "Hide", "Details"),
                                move |this, cx| {
                                    let d = dom_id.clone();
                                    this.update_apps_ui(cx, |st| {
                                        st.expanded_mcp_domain =
                                            (st.expanded_mcp_domain.as_deref() != Some(d.as_str()))
                                                .then_some(d);
                                    });
                                },
                                cx,
                            )),
                        cx,
                    ))
                    .when(expanded, |el| {
                        let allow = if entry.explicit_remote_allowlist.is_empty() {
                            "None (local localhost MCP only)".to_owned()
                        } else {
                            entry.explicit_remote_allowlist.join(", ")
                        };
                        el.child(div().px_3().pb_2().child(UiSurface::quiet(
                            format!(
                                "Reviewed by: {} · Explicit remote allowlist: {allow}",
                                entry.reviewed_by
                            ),
                            cx,
                        )))
                    })
                    .into_any_element()
            })
            .collect();

        for extra in registry.iter().filter(|d| {
            !matrix
                .domains
                .iter()
                .any(|m| matches_registry_domain(&m.domain_id, d))
        }) {
            rows.push(Row::kv_sub(
                format!("{} (live registry)", extra.domain_id),
                format!(
                    "Read-only: {} · Mutating/Propose: {} · Remote default: false (local localhost only)",
                    extra.read_tools.len(),
                    extra.propose_tools.len()
                ),
                "0 remote allowed",
                cx,
            ));
        }
        rows
    }
}
