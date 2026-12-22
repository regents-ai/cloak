//! Preview an MCP import without repeating secret values in the review rows.

use std::collections::BTreeSet;

use super::super::state::{AppsPostureStamp, AppsUiState};
use crate::workspace::WorkspaceWindow;
use cloak_core::external_mcp::{
    EXTERNAL_MCP_MAX_PAYLOAD_BYTES, EXTERNAL_MCP_MAX_SERVERS, ExternalMcpError,
    ExternalMcpPostureDecision, ExternalMcpServerConfig, ExternalMcpTransport,
    evaluate_external_mcp_posture, parse_mcp_json_import,
};
use cloak_core::trust_bundle::sha256_hex;
use cloak_desktop_service::ServiceError;
use cloak_ui_kit::{ActionBar, Btn, ConfirmSheet, Format, NoticeTone, PostureBanner, UiSurface};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::v_flex;
use gpui_kit::*;

const MCP_JSON_HINT: &str = r#"{
  "mcpServers": {
    "zotero": { "command": "uvx", "args": ["zotero-mcp"] },
    "obsidian": { "command": "npx", "args": ["-y", "mcp-obsidian", "/path/to/vault"] }
  }
}"#;

fn safe_service_error(err: &ServiceError) -> &'static str {
    match err {
        ServiceError::Locked(_) => "Unlock Cloak before importing MCP servers.",
        ServiceError::ExecutionBlocked(_) => "Session changed. Review the import again.",
        _ => "Could not import servers. Check server names and storage.",
    }
}

fn safe_parse_error(err: &ExternalMcpError) -> &'static str {
    match err {
        ExternalMcpError::PayloadTooLarge(_) => "Input exceeds the safety size limit.",
        ExternalMcpError::UnsafeCommand(_) => "Refused unsafe server command in mcp.json.",
        ExternalMcpError::PostureBlocked(_) => "Import is blocked under the current posture.",
        ExternalMcpError::InvalidConfig(_) => "Check the JSON, server names and connection values.",
        _ => "Could not validate mcp.json input.",
    }
}

fn input_digest(raw: &str) -> String {
    match raw.len() {
        n if n > EXTERNAL_MCP_MAX_PAYLOAD_BYTES => format!("oversize:{n}"),
        _ => sha256_hex(raw.as_bytes()),
    }
}

fn clean_name(raw: &str, fallback: &str) -> String {
    if raw.contains("://") || raw.contains('?') {
        return "URL-named server (redacted)".into();
    }
    let parts: Vec<_> = raw
        .split(|c: char| c.is_control() || c.is_whitespace())
        .filter(|p| !p.is_empty())
        .collect();
    let cut: String = parts.join(" ").chars().take(36).collect();
    Format::pick(cut.trim().is_empty(), fallback, cut.trim()).to_owned()
}

fn transport_label(cfg: &ExternalMcpServerConfig) -> &'static str {
    match &cfg.transport {
        ExternalMcpTransport::Stdio { .. } if cfg.requires_network => "Local stdio (network)",
        ExternalMcpTransport::Stdio { .. } => "Local stdio",
        ExternalMcpTransport::StreamableHttp { .. } if !cfg.is_remote() => "Local HTTP (loopback)",
        ExternalMcpTransport::StreamableHttp { .. } => "Remote HTTPS",
    }
}

pub(super) fn open_modal(ws: &WorkspaceWindow, w: &mut Window, cx: &mut Context<WorkspaceWindow>) {
    ws.clear_mcp_overlays(w, cx);
    let ta = cx.new(|cx| {
        TextareaState::new(w, cx)
            .soft_wrap(true)
            .rows(7)
            .placeholder(MCP_JSON_HINT)
    });
    cx.subscribe(&ta, |_, _, ev: &InputEvent, cx| {
        if matches!(ev, InputEvent::Change) {
            cx.notify();
        }
    })
    .detach();
    ta.update(cx, |state, cx| state.focus(w, cx));
    ws.update_apps_ui(cx, |st| {
        st.mcp_import_textarea = Some(ta);
        st.mcp_import_open = true;
    });
}

fn submit_import(
    ws: &WorkspaceWindow,
    expected_digest: &str,
    selected: &BTreeSet<String>,
    stamp: AppsPostureStamp,
    w: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
) {
    if ws.is_any_break_ui_active(cx) {
        return;
    }
    let Some(ta) = ws.apps_ui(cx).and_then(|s| s.mcp_import_textarea.clone()) else {
        return;
    };
    let sess = ws.session.read(cx);
    let stale = sess.locked
        || sess.service_generation != stamp.service_generation
        || sess.policy_epoch != stamp.policy_epoch;
    let raw = ta.read(cx).value().to_string();
    if stale || input_digest(&raw) != expected_digest {
        let msg = "The import changed. Check the preview.";
        return ws.apps_note(NoticeTone::SecurityOrange, msg, cx);
    }
    ws.clear_mcp_overlays(w, cx);
    let selected = selected.clone();
    ws.run_mcp(
        false,
        move |svc| {
            let (n, s) = svc
                .external_mcp_import_for_session(
                    &raw,
                    stamp.service_generation,
                    stamp.policy_epoch,
                    Some(&selected),
                )
                .map_err(|e| safe_service_error(&e).to_owned())?;
            let lbl = Format::plural(n, "MCP server", "MCP servers");
            let msg = format!("Imported {lbl} with read-only tools.");
            Ok((s, Some((NoticeTone::LiveGreen, msg))))
        },
        cx,
    );
}

pub(super) fn render_review(
    ws: &WorkspaceWindow,
    ui: &AppsUiState,
    stamp: AppsPostureStamp,
    busy: bool,
    window: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
) -> Stateful<Div> {
    let ta_opt = ui.mcp_import_textarea.as_ref();
    let raw = ta_opt.map(|ta| ta.read(cx).value()).unwrap_or_default();
    let digest = input_digest(raw.as_ref());
    let existing = &ui.external_mcp.servers;
    let mut selected = BTreeSet::new();
    let (posture, tor_ok) = ws.service.external_mcp_posture();
    let writable = !ws.is_any_break_ui_active(cx)
        && !ws.service.is_fixture_mode()
        && !ws.service.has_external_readonly_host()
        && !stamp.locked;
    let parsed = (!raw.trim().is_empty()).then(|| parse_mcp_json_import(raw.as_ref()));
    let (mut can_import, mut review) = (false, Vec::<AnyElement>::new());
    match parsed {
        None => review.push(
            UiSurface::quiet("Paste {\"mcpServers\": { ... }} to review.", cx).into_any_element(),
        ),
        Some(Err(e)) => {
            let err = safe_parse_error(&e);
            let note = PostureBanner::note(NoticeTone::SecurityOrange, "Review blocked", err, cx);
            review.push(note.into_any_element());
        }
        Some(Ok(entries)) => {
            let skipped = window.use_keyed_state(
                format!("mcp-import-selection-{:?}", ta_opt.map(Entity::entity_id)),
                cx,
                |_, _| BTreeSet::<String>::new(),
            );
            let rows = entries
                .iter()
                .map(|e| {
                    let c = &e.config;
                    let keys = e.secrets.env.len() + e.secrets.headers.len();
                    let mut sub = transport_label(c).to_owned();
                    if keys > 0 {
                        sub.push_str(&format!(
                            " · {}",
                            Format::plural(keys, "protected value", "protected values")
                        ));
                    }
                    let duplicate = existing.iter().any(|s| s.id == c.id);
                    let (badge, tone) = if duplicate {
                        ("Already added", NoticeTone::Neutral)
                    } else if !c.enabled {
                        ("Disabled", NoticeTone::Neutral)
                    } else {
                        match evaluate_external_mcp_posture(c, posture) {
                            ExternalMcpPostureDecision::Blocked { reason } => {
                                sub.push_str(&format!(" · {reason}"));
                                ("Blocked", NoticeTone::SecurityOrange)
                            }
                            ExternalMcpPostureDecision::Allowed { via_tor: true } if !tor_ok => {
                                ("Needs Tor", NoticeTone::SecurityOrange)
                            }
                            ExternalMcpPostureDecision::Allowed { via_tor: true } => {
                                ("Via Tor", NoticeTone::InfoBlue)
                            }
                            ExternalMcpPostureDecision::Allowed { .. } => {
                                ("New", NoticeTone::InfoBlue)
                            }
                        }
                    };
                    let id = c.id.clone();
                    let checked = !duplicate && !skipped.read(cx).contains(&id);
                    if checked {
                        selected.insert(id.clone());
                    }
                    let skipped = skipped.clone();
                    let check = UiSurface::checkbox(
                        format!("mcp-choose-{id}"),
                        clean_name(&c.name, &c.id),
                        checked,
                        duplicate || busy || !writable,
                        cx.listener(move |_, on: &bool, _, cx| {
                            skipped.update(cx, |set, _| {
                                if *on {
                                    set.remove(&id);
                                } else {
                                    set.insert(id.clone());
                                }
                            });
                            cx.notify();
                        }),
                    );
                    v_flex()
                        .gap_1()
                        .p_2()
                        .child(
                            UiSurface::row_wrap()
                                .justify_between()
                                .child(check)
                                .child(cloak_ui_kit::StatusPill::label(badge, tone, cx)),
                        )
                        .child(UiSurface::quiet(sub, cx))
                        .into_any_element()
                })
                .collect::<Vec<_>>();
            review.push(
                UiSurface::group_rows("mcp-import-preview-rows", rows, cx).into_any_element(),
            );
            if existing.len() + selected.len() > EXTERNAL_MCP_MAX_SERVERS {
                review.push(
                    UiSurface::quiet("Select fewer servers to import.", cx).into_any_element(),
                );
            } else {
                can_import = writable && !selected.is_empty();
            }
        }
    }
    let editor = ta_opt.map(|ta| {
        let input = Textarea::new(ta)
            .aria_label("Import mcp.json")
            .w_full()
            .h(px(150.));
        div().id("mcp-import-textarea").w_full().child(input)
    });
    let bar = ActionBar::new("mcp-import-actions")
        .bordered_top(true)
        .primary(Btn::v_win(
            "mcp-import-submit",
            format!(
                "Import {}",
                Format::plural(selected.len(), "server", "servers")
            ),
            Btn::Primary,
            busy || !can_import,
            move |t, w, cx| submit_import(t, &digest, &selected, stamp, w, cx),
            cx,
        ))
        .secondary(Btn::v_win_act(
            "mcp-import-cancel",
            "Cancel",
            Btn::Ghost,
            |t, w, cx| t.clear_mcp_overlays(w, cx),
            cx,
        ))
        .render(cx);
    ConfirmSheet::modal(
        "mcp-hub-import-modal",
        "Import mcp.json",
        Some("Existing servers stay unchanged. Tools start read-only.".into()),
        "mcp-import-close",
        cx.listener(|t, _, w, cx| t.clear_mcp_overlays(w, cx)),
        cx,
    )
    .child(
        ConfirmSheet::clamped_scroll("mcp-import-scroll", window)
            .gap_2()
            .children(editor)
            .children(review),
    )
    .child(bar)
}
