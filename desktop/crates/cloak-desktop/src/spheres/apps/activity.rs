//! Connected Apps -> Live Activity (recent Door requests and the virtualized SQLite ledger)
//! and Permissions (Personal Permission Center backed by `permissions/grants.json` +
//! Independently Authoritative MCP Authz Matrix).

use super::break_ui::{LiveActivityRow, build_extra_activity_rows, preview_perm_grants};
use super::state::{
    AppsPostureStamp, AppsSphereGlobal, AppsUiState, PermissionGrantUiRow,
    load_permission_grants_readonly, reject_store_and_lock_symlink, stamp_from_session,
};
use crate::workspace::WorkspaceWindow;
use cloak_core::app_platform::{
    DEFAULT_JOURNAL_MAX_BYTES, DomainMcpDescriptor, domain_mcp_registry, read_bounded_json,
};
use cloak_core::permissions::{
    ContextPermissionScope, PermissionCenter, PermissionDuration, PermissionGrant,
};
use cloak_core::state::ActivityEntryDto;
use cloak_desktop_service::domains::door_gateway::ConnectedActivity;
use cloak_platform::chrome::{AppsSubRoute, CloakDestination};
use cloak_ui_kit::{
    BreakUiMode, Btn, NoticeTone, act_btn, action_row, adaptive_row, banner, btn_pair,
    choice_strip, end_truncate, grouped_rows, header_bar, human_plural, kv_sub, list_or_notice,
    maybe_group_rows, notice_banner, pick, quiet_value, row_wrap, section_sub, v_scroll,
    vlist_flex_frame, vlist_row,
};
use gpui_kit::component::{
    ActiveTheme as _, h_flex,
    input::{Input, InputEvent},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde::Deserialize;
use std::sync::OnceLock;
use uuid::Uuid;

const BUNDLED_MCP_AUTHZ_MATRIX_JSON: &str =
    include_str!("../../../../../../reference/mcp-authz-matrix.v1.json");
const REQUEST_NOT_FOUND: &str = "Request not found in recent activity";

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
        || (matrix_id == "science_bio_mol" && reg.domain_id == "science")
        || (matrix_id == "agent_home_packs" && reg.domain_id == "agent_home")
        || (matrix_id == "regents_work" && reg.domain_id == "regents")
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
    // Door only accepts POST on these routes. A generic "Local API" entry has no known method.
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
    let source = end_truncate(&row.source, 32);
    let detail = end_truncate(&row.detail, 52);
    let right = h_flex()
        .gap_2()
        .items_center()
        .child(quiet_value(row.outcome, cx))
        .when(row.request_id.is_none(), |el| {
            el.child(quiet_value(row.timestamp_label.clone(), cx))
        });
    let item = vlist_row(
        row.request_id
            .map_or_else(|| ("apps-act-row", ix).into(), ElementId::Uuid),
        48.0,
        cx.theme().border,
        format!("[{}] {}", row.category, end_truncate(&row.title, 60)),
        Some(format!("{source} · {detail}").into()),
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
        let Some(my_gen) = ({
            let st = cx
                .default_global::<AppsSphereGlobal>()
                .0
                .entry_mut(&self.window_id);
            (!st.perm_busy).then(|| st.next_perm_gen())
        }) else {
            return;
        };
        let data_dir = self.service.data_dir();
        crate::integration_shell::spawn_bg_apply(
            cx,
            move || load_permission_grants_readonly(&data_dir),
            move |this, (grants, err), cx| {
                this.update_apps_ui(cx, |st| {
                    if st.perm_gen == my_gen && !st.perm_busy {
                        st.perm_grants = grants;
                        st.perm_grants_error = err;
                    }
                });
            },
        );
    }

    fn trigger_revoke_permission_grant(&self, grant_id: String, cx: &mut Context<Self>) {
        if self.is_any_break_ui_active(cx) {
            self.update_apps_ui(cx, |st| {
                st.dismissed_preview_ids.insert(grant_id);
            });
            return;
        }
        let stamp = stamp_from_session(self.session.read(cx));
        if stamp.locked {
            self.update_apps_ui(cx, |st| {
                st.set_notice(
                    NoticeTone::SecurityOrange,
                    "Unlock Cloak before revoking a permission grant.",
                );
            });
            return;
        }
        let Ok(uuid) = Uuid::parse_str(&grant_id) else {
            self.update_apps_ui(cx, |st| {
                st.set_notice(NoticeTone::SecurityOrange, "Invalid permission grant ID.");
            });
            return;
        };
        let (my_gen, busy) = {
            let st = cx
                .default_global::<AppsSphereGlobal>()
                .0
                .entry_mut(&self.window_id);
            if st.perm_busy {
                (0, true)
            } else {
                st.perm_busy = true;
                (st.next_perm_gen(), false)
            }
        };
        if busy {
            return;
        }
        cx.notify();
        let data_dir = self.service.data_dir();
        crate::integration_shell::spawn_bg_apply(
            cx,
            move || {
                let perms_dir = data_dir.join("permissions");
                let grants_path = perms_dir.join("grants.json");
                let audit_path = perms_dir.join("audit.json");
                let res = (|| -> Result<bool, String> {
                    reject_store_and_lock_symlink(&grants_path, "permission grant store")?;
                    reject_store_and_lock_symlink(&audit_path, "permission audit store")?;
                    let _ = read_bounded_json::<Vec<PermissionGrant>>(
                        &grants_path,
                        DEFAULT_JOURNAL_MAX_BYTES,
                    )
                    .map_err(|e| {
                        format!(
                            "Permission grant store is unreadable or corrupted (left intact): {e}"
                        )
                    })?;
                    let mut center = PermissionCenter::open(&data_dir);
                    if center.is_grants_corrupted() {
                        return Err(
                            "Permission grant store is corrupted; fix permissions/grants.json \
                             before modifying grants."
                                .into(),
                        );
                    }
                    let revoked = center.revoke(uuid);
                    if let Some(err) = center.last_persistence_error() {
                        return Err(format!("Could not persist grant revocation: {err}"));
                    }
                    Ok(revoked)
                })();
                let reloaded = load_permission_grants_readonly(&data_dir);
                (res, reloaded)
            },
            move |this, (res, (grants, err)), cx| {
                let live_stamp = stamp_from_session(this.session.read(cx));
                this.update_apps_ui(cx, |st| {
                    if st.perm_gen != my_gen {
                        return;
                    }
                    st.perm_busy = false;
                    if live_stamp.service_generation != stamp.service_generation {
                        return;
                    }
                    st.perm_grants = grants;
                    st.perm_grants_error = err;
                    match res {
                        Ok(true) => st.set_notice(
                            NoticeTone::InfoBlue,
                            "Revoked permission grant in permissions/grants.json.",
                        ),
                        Ok(false) => st.set_notice(
                            NoticeTone::InfoBlue,
                            "Permission grant was already revoked or expired.",
                        ),
                        Err(msg) => st.set_notice(NoticeTone::SecurityOrange, msg),
                    }
                });
            },
        );
    }

    fn current_door_activity(&self, cx: &App) -> Option<Vec<ActivityEntryDto>> {
        let session = self.session.read(cx);
        if session.locked || self.is_any_break_ui_active(cx) {
            return None;
        }
        self.service
            .door_recent_activity(session.service_generation)
            .ok()
    }

    /// Keep the legacy slice parameter, but never trust a caller's potentially stale snapshot.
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
                return banner(
                    NoticeTone::Neutral,
                    "Activity unavailable",
                    "Unlock Cloak or wait for your session to refresh.",
                    cx,
                )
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
                Some(r) => {
                    let summary = format!(
                        "{} · {} · {} · {}",
                        r.source, r.title, r.detail, r.timestamp_label
                    );
                    grouped_rows(
                        "apps-inspected-request",
                        [
                            kv_sub(r.source, r.title, r.detail, cx),
                            kv_sub("Request", id.to_string(), r.timestamp_label, cx),
                        ],
                        cx,
                    )
                    .role(Role::Group)
                    .aria_label(format!("Request {id}"))
                    .aria_description(summary)
                    .test_support()
                    .into_any_element()
                }
                None => banner(
                    NoticeTone::Neutral,
                    REQUEST_NOT_FOUND,
                    "Return to Live Activity to see the latest requests.",
                    cx,
                )
                .id("apps-missing-request")
                .role(Role::Status)
                .aria_label(REQUEST_NOT_FOUND)
                .test_support()
                .into_any_element(),
            };
            return v_flex()
                .gap_3()
                .child(detail)
                .child(act_btn(
                    "apps-show-all-activity",
                    "Back to Live Activity",
                    Btn::Ghost,
                    cx.listener(|this, _, _, cx| {
                        this.update_apps_ui(cx, AppsUiState::clear_request_inspection)
                    }),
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
            let generation = session.service_generation;
            let snapshot = self.service.snapshot().ok();
            let current = snapshot.filter(|s| !s.locked && s.service_generation == generation);
            let activity = self.service.list_unified_activity(generation);
            let (Some(snap), Ok(events)) = (current, activity) else {
                return notice_banner(NoticeTone::Neutral, "Activity unavailable", None, cx)
                    .into_any_element();
            };
            let mut fresh: Vec<_> = events.into_iter().map(activity_row).collect();
            let ledger = snap.recent_audit.into_iter().rev();
            fresh.extend(ledger.map(|ev| LiveActivityRow {
                request_id: None,
                seq: ev.sequence,
                category: if ev.event_kind.contains("proposal")
                    || ev.event_kind.contains("owner")
                    || ev.event_kind.contains("attempt")
                {
                    "Proposals"
                } else {
                    "Lifecycle"
                },
                source: format!("SQLite Ledger · {}", ev.proposal_id),
                title: ev.event_kind,
                detail: ev.opaque_message,
                outcome: "Logged",
                timestamp_label: format!("seq #{}", ev.sequence),
            }));
            let st = self.apps_ui_mut(cx);
            st.cached_audit_key = Some(audit_key);
            st.cached_audit_rows = fresh.clone();
            fresh
        };

        let max_seq = live_audit_rows.iter().map(|r| r.seq).max().unwrap_or(0);
        let live_query = ui
            .activity_search_input
            .as_ref()
            .map(|inp| inp.read(cx).value().to_string())
            .unwrap_or_else(|| ui.activity_search_query.clone());
        let q = live_query.trim().to_ascii_lowercase();
        let rows: Vec<_> = live_audit_rows
            .into_iter()
            .chain(build_extra_activity_rows(break_mode, max_seq))
            .filter(|r| {
                (ui.activity_category_filter == "All" || r.category == ui.activity_category_filter)
                    && (q.is_empty()
                        || r.title.to_ascii_lowercase().contains(&q)
                        || r.source.to_ascii_lowercase().contains(&q)
                        || r.detail.to_ascii_lowercase().contains(&q))
            })
            .collect();
        let count = rows.len();

        let (wid_cat, weak_cat) = (self.window_id.clone(), cx.weak_entity());
        let filters = btn_pair(
            choice_strip(
                "act-cat",
                &[
                    ("All", "All"),
                    ("Firewall", "Firewall"),
                    ("MCP", "MCP"),
                    ("Proposals", "Proposals"),
                    ("Lifecycle", "Lifecycle"),
                ],
                ui.activity_category_filter,
                move |cat, _, cx| {
                    cx.default_global::<AppsSphereGlobal>()
                        .0
                        .entry_mut(&wid_cat)
                        .activity_category_filter = cat;
                    let _ = weak_cat.update(cx, |_, cx| cx.notify());
                },
            ),
            act_btn(
                "act-open-search-btn",
                pick(
                    ui.activity_search_input.is_some(),
                    "Focus Filter",
                    "Filter text…",
                ),
                Btn::Ghost,
                cx.listener(|this, _, window, cx| {
                    AppsSphereGlobal::ensure_window_eviction(&this.window_id, window, cx);
                    let existing = cx
                        .default_global::<AppsSphereGlobal>()
                        .0
                        .entry_mut(&this.window_id)
                        .activity_search_input
                        .clone();
                    let inp = existing.unwrap_or_else(|| {
                        let i = cx.new(|cx| {
                            cloak_ui_kit::capped_input(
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
                    let fh = inp.focus_handle(cx);
                    window.focus(&fh, cx);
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
            .child(header_bar(
                format!("Live Activity ({})", human_plural(count, "event", "events")),
                Some(
                    format!("Recorded activity on this device · Cloak Door port {door_port}")
                        .into(),
                ),
                Some(filters),
                cx,
            ))
            .when_some(ui.activity_search_input.clone(), |el, inp| {
                el.child(Input::new(&inp).id("apps-activity-search-input").w_full())
            })
            .child(list_or_notice(
                count == 0,
                "No matching activity events",
                "Clear filters or trigger a Connected App or review action to record events.",
                cx,
                |cx| {
                    vlist_flex_frame(
                        "apps-activity-virtual-frame",
                        260.0,
                        uniform_list(
                            "apps-activity-uniform-list",
                            count,
                            cx.processor(move |_this, range: std::ops::Range<usize>, _, cx| {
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

    pub(super) fn render_permissions_tab(
        &self,
        ui: &AppsUiState,
        stamp: AppsPostureStamp,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let matrix = bundled_mcp_matrix();
        let registry = domain_mcp_registry();
        let break_mode = self.break_ui_mode(cx);
        let display_grants = if break_mode == BreakUiMode::Normal {
            ui.perm_grants.clone()
        } else {
            preview_perm_grants(break_mode, &ui.dismissed_preview_ids)
        };
        let disable_revoke = break_mode == BreakUiMode::Normal && (stamp.locked || ui.perm_busy);

        v_scroll("apps-permissions-scroll")
            .gap_4()
            .child(header_bar(
                format!(
                    "Context Permission Grants ({})",
                    human_plural(display_grants.len(), "grant", "grants")
                ),
                Some(
                    "Scoped, revocable context grants persisted in permissions/grants.json; \
                     hard-blocked scopes can never be granted."
                        .into(),
                ),
                Some(
                    act_btn(
                        "apps-perm-refresh-btn",
                        "Refresh",
                        Btn::Ghost,
                        cx.listener(|this, _, _, cx| this.trigger_permissions_refresh(cx)),
                    )
                    .into_any_element(),
                ),
                cx,
            ))
            .when_some(
                (break_mode == BreakUiMode::Normal)
                    .then(|| ui.perm_grants_error.clone())
                    .flatten(),
                |el, msg| el.child(notice_banner(NoticeTone::SecurityOrange, msg, None, cx)),
            )
            .child(self.render_permission_grants_group(&display_grants, disable_revoke, cx))
            .child(banner(
                NoticeTone::SecurityOrange,
                format!(
                    "Permanently Hard-Blocked Scopes ({})",
                    matrix.hard_blocked_scopes.len()
                ),
                ContextPermissionScope::ALL
                    .iter()
                    .filter(|s| s.is_hard_blocked())
                    .map(|s| s.title())
                    .collect::<Vec<_>>()
                    .join(" · "),
                cx,
            ))
            .child(section_sub(
                format!(
                    "MCP Authorization Matrix ({} matrix rows · {} live domains)",
                    matrix.domains.len(),
                    registry.len()
                ),
                matrix.policy_note.clone(),
                cx,
            ))
            .child(self.render_mcp_authz_matrix_group(ui, matrix, registry, cx))
    }

    fn render_permission_grants_group(
        &self,
        grants: &[PermissionGrantUiRow],
        disable_revoke: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let rows: Vec<AnyElement> = grants
            .iter()
            .map(|grant| {
                let gid = grant.id.clone();
                let dur = match grant.duration {
                    PermissionDuration::Once => "Once",
                    PermissionDuration::OneHour => "1 hour",
                    PermissionDuration::UntilRevoked => "Until revoked",
                };
                let uses = grant
                    .remaining_uses
                    .map(|u| format!(" · {} left", human_plural(u as usize, "use", "uses")))
                    .unwrap_or_default();
                action_row(
                    format!(
                        "{} · {}",
                        end_truncate(&grant.app_name, 34),
                        grant.scope.title()
                    ),
                    format!("{dur}{uses} · {}", grant.budget_label),
                    (
                        format!("revoke-perm-{gid}"),
                        "Revoke",
                        Btn::Danger,
                        disable_revoke,
                    ),
                    cx.listener(move |this, _, _, cx| {
                        this.trigger_revoke_permission_grant(gid.clone(), cx);
                    }),
                    cx,
                )
            })
            .collect();
        maybe_group_rows(
            "apps-permission-grants-group",
            "No active Context Permission grants. Apps will prompt on next access.",
            rows,
            cx,
        )
    }

    fn render_mcp_authz_matrix_group(
        &self,
        ui: &AppsUiState,
        matrix: &McpMatrixDoc,
        registry: &[DomainMcpDescriptor],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut rows: Vec<AnyElement> = matrix
            .domains
            .iter()
            .map(|entry| {
                let reg_match = registry
                    .iter()
                    .find(|d| matches_registry_domain(&entry.domain_id, d));
                let (read_cnt, propose_cnt) = if let Some(d) = reg_match {
                    (d.read_tools.len(), d.propose_tools.len())
                } else {
                    let w = entry
                        .explicit_remote_allowlist
                        .iter()
                        .filter(|t| t.contains("_write_") || t.contains("_propose_"))
                        .count();
                    (entry.explicit_remote_allowlist.len().saturating_sub(w), w)
                };
                let expanded = ui.expanded_mcp_domain.as_deref() == Some(entry.domain_id.as_str());
                let dom_id = entry.domain_id.clone();
                let summary = format!(
                    "Read-only: {read_cnt} · Mutating/Propose: {propose_cnt} · Proposal required: \
                     {} · Remote default: {}",
                    pick(entry.requires_proposal_for_mutations, "Yes", "No"),
                    pick(
                        entry.remote_allowed_by_default,
                        "true",
                        "false (explicit allowlist only)"
                    ),
                );
                v_flex()
                    .child(adaptive_row(
                        format!("{} ({})", entry.domain_id, entry.prefixes.join(", ")),
                        Some(summary.into()),
                        row_wrap()
                            .child(quiet_value(
                                format!("{} remote allowed", entry.explicit_remote_allowlist.len()),
                                cx,
                            ))
                            .child(act_btn(
                                format!("mcp-matrix-exp-{}", entry.domain_id),
                                pick(expanded, "Hide", "Details"),
                                Btn::Ghost,
                                cx.listener(move |this, _, _, cx| {
                                    let d = dom_id.clone();
                                    this.update_apps_ui(cx, |st| {
                                        st.expanded_mcp_domain =
                                            (st.expanded_mcp_domain.as_deref() != Some(d.as_str()))
                                                .then_some(d);
                                    });
                                }),
                            )),
                        cx,
                    ))
                    .when(expanded, |el| {
                        let allow = if entry.explicit_remote_allowlist.is_empty() {
                            "None (local localhost MCP only)".to_owned()
                        } else {
                            entry.explicit_remote_allowlist.join(", ")
                        };
                        el.child(div().px_3().pb_2().child(quiet_value(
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
            rows.push(kv_sub(
                format!("{} (live registry)", extra.domain_id),
                format!(
                    "Read-only: {} · Mutating/Propose: {} · Remote default: false (local \
                     localhost only)",
                    extra.read_tools.len(),
                    extra.propose_tools.len()
                ),
                "0 remote allowed",
                cx,
            ));
        }

        grouped_rows("apps-mcp-authz-matrix-group", rows, cx)
    }
}
