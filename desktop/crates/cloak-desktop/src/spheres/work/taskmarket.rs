use super::state::TaskDetailIntent::{Inspect, IsolatedChat};
use super::state::{Cx, TaskDetailIntent, WorkWorkbenchView, is_hex_id, task_url};
use crate::router::cloud_settings_anchor;
use crate::state::AppSession;
use cloak_core::taskmarket::{TASKMARKET_NETWORKS, task_link_target, validate_taskmarket_path_id};
use cloak_ui_kit::{
    Btn::{self, Ghost, Primary},
    EmptyState, Format,
    NoticeTone::SecurityOrange,
    PostureBanner, Row, UiSurface,
};
use gpui_kit::*;
use std::path::PathBuf;

pub(crate) enum TaskLookup {
    DirectId {
        id: String,
        link_base: Option<&'static str>,
        canonical_url: Option<String>,
    },
    ReferenceCode {
        code: String,
        link_base: Option<&'static str>,
    },
}

impl TaskLookup {
    pub(crate) fn display_label(&self) -> &str {
        match self {
            Self::DirectId { id, .. } => id,
            Self::ReferenceCode { code, .. } => code,
        }
    }

    pub(crate) fn canonical_input(&self) -> String {
        match self {
            Self::DirectId {
                canonical_url, id, ..
            } => canonical_url.as_ref().unwrap_or(id).clone(),
            Self::ReferenceCode { code, link_base } => {
                link_base.map_or_else(|| code.clone(), |base| task_url(base, code))
            }
        }
    }

    pub(crate) fn matches_row(&self, row_id: &str, ref_code: Option<&str>) -> bool {
        let value = match self {
            Self::DirectId { .. } => Some(row_id),
            Self::ReferenceCode { .. } => ref_code,
        };
        value.is_some_and(|v| v.eq_ignore_ascii_case(self.display_label()))
    }
}

pub(crate) fn extract_task_lookup(raw: &str) -> Option<TaskLookup> {
    let is_code = |s: &str| {
        (8..=24).contains(&s.len())
            && s.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("TSK-"))
            && s[4..].bytes().all(|b| b.is_ascii_alphanumeric())
    };
    let mut tokens = raw
        .split_whitespace()
        .flat_map(|s| s.split("]("))
        .map(|w| w.trim_matches(|c: char| "()[]<>\"',.;!?:".contains(c)));
    let link = tokens.clone().find_map(|t| {
        let page = t.strip_prefix("https://").unwrap_or(t);
        let (host, path) = page.split_once("/tasks/")?;
        let host = host.strip_prefix("www.").unwrap_or(host);
        let net = TASKMARKET_NETWORKS
            .iter()
            .find(|n| n.web_origin.strip_prefix("https://") == Some(host))?;
        let path = path.split(['?', '#']).next()?.trim_end_matches('/');
        let (id, tab) = path.split_once('/').unwrap_or((path, ""));
        match tab {
            "" | "submissions" | "brief" | "entries" | "activity" | "bids" | "pitches" => Some((
                validate_taskmarket_path_id("taskId", id).ok()?,
                Some(net.api_base_url),
            )),
            _ => None,
        }
    });
    let (id, link_base) = link.or_else(|| {
        let bare = tokens
            .clone()
            .find(|s| is_code(s))
            .or_else(|| tokens.find(|s| is_hex_id(s)))?;
        Some((bare, None))
    })?;
    if is_code(id) {
        let code = id.to_ascii_uppercase();
        return Some(TaskLookup::ReferenceCode { code, link_base });
    }
    let mut id = id.to_owned();
    if is_hex_id(&id) {
        id.make_ascii_lowercase();
    }
    let canonical_url = link_base.map(|base| task_url(base, &id));
    Some(TaskLookup::DirectId {
        id,
        link_base,
        canonical_url,
    })
}

pub(crate) struct TaskmarketAgentHandoff {
    pub task_id: String,
    pub reference_code: Option<String>,
    pub tool_id: Option<String>,
    pub tool_name: String,
    pub workspace_path: PathBuf,
    pub shell_command: Option<String>,
    pub prompt_seed: String,
    pub is_gui: bool,
    pub wired: bool,
    pub requires_tap: bool,
    pub tap_ready: bool,
    pub free_submission: bool,
    pub expects_video: bool,
}

pub(crate) fn brief_expects_video(description: &str) -> bool {
    let text = description.to_ascii_lowercase();
    let formats = [".mp4", "mp4 format", "video/mp4", ".mov"];
    text.contains("horizontal video")
        || text.contains("1920")
        || formats.iter().any(|s| text.contains(*s))
}

pub(crate) fn format_expiry_short(secs: i64) -> String {
    match secs {
        ..=0 => "Expired".into(),
        1..60 => "<1m left".into(),
        60..3600 => format!("{}m left", secs / 60),
        3600..86400 => format!("{}h left", secs / 3600),
        _ => format!("{}d left", secs / 86400),
    }
}

impl WorkWorkbenchView {
    pub(crate) fn render_taskmarket_panel_body(&self, s: &AppSession, cx: &mut Cx) -> Div {
        let tm = &self.tm;
        let blocked = s.locked || !self.is_network_allowed(s);
        let mut top = UiSurface::col();
        if let Some(q) = &tm.pending_lookup_query {
            let title = format!("Task lookup queued · {}", Format::middle_truncate(q, 42));
            let (reason, offer_direct) = self.taskmarket_lookup_hint(s);
            let note = PostureBanner::new(SecurityOrange, title)
                .body(reason)
                .render(cx);
            let retry = Btn::v_ghost("tm-retry", "Retry", Self::retry_taskmarket_lookup, cx);
            let mut bar = UiSurface::bar().child(retry);
            if !s.locked && !self.is_network_allowed(s) {
                let anchor = cloud_settings_anchor(s.offline_session_enforced);
                let cb = cx.listener(move |v, _, w, cx| v.open_global_settings(anchor, w, cx));
                bar = bar.child(Btn::act("tm-settings", "Open Settings", Ghost, cb));
            } else if offer_direct {
                let direct = Self::use_direct_and_retry_lookup;
                bar = bar.child(Btn::v_ghost("tm-direct", "Use Direct", direct, cx));
            }
            let dismiss =
                Btn::v_ghost("tm-dismiss", "Dismiss", Self::dismiss_taskmarket_lookup, cx);
            top = top.child(note).child(bar.child(dismiss));
        }
        if let Some(e) = &tm.highlighted_partial_error {
            top = top.child(
                PostureBanner::new(SecurityOrange, e.clone())
                    .maybe_body(None)
                    .render(cx),
            );
        }
        if let Some(r) = &tm.pending_detail_retry {
            let title = format!("Full brief unavailable for {}", r.row.id);
            let cb = cx.listener(|v, _, w, cx| v.retry_pending_taskmarket_detail(w, cx));
            let retry = Btn::act("tm-detail-retry-btn", "Retry", Primary, cb);
            let note = PostureBanner::new(SecurityOrange, title)
                .body(r.error.clone())
                .render(cx);
            let bar = UiSurface::bar().id("tm-detail-retry-banner");
            top = top.child(bar.child(note).child(retry));
        }
        let mut rows = Vec::new();
        let sel = self.selected_row(cx);
        if let Some(b) = sel.as_ref().and_then(|r| r.public_brief.as_ref()) {
            let mut links = UiSurface::row_wrap();
            if let Some(url) = b.web_url.clone().filter(|u| task_link_target(u).is_some()) {
                let open = move |_: &ClickEvent, _: &mut Window, cx: &mut App| cx.open_url(&url);
                links = links.child(Btn::act("tm-web", "Open on Taskmarket ↗", Ghost, open));
            }
            let summary = b.summary_line(tm.tap_ready, tm.tap_pending);
            rows.push(Row::sub("Selected task", summary, links, cx));
            if b.is_full_detail && !b.description.is_empty() {
                let preview = Format::end_truncate(&b.description, 420);
                rows.push(Row::sub("Untrusted task brief", preview, div(), cx));
                if brief_expects_video(&b.description) {
                    let note = "Video deliverable — save your .mp4 in the workspace folder \
                                (MP4 upload up to 500 MB; verify audio & duration before submitting).";
                    rows.push(EmptyState::padded_quiet(note, cx));
                }
            }
        }
        let (disabled, hint) = tm.assignment_hint(sel.as_ref(), s.locked);
        let cb = cx.listener(|v, _, w, cx| v.launch_selected_taskmarket_draft(w, cx));
        let title = "Open Isolated Local Chat";
        let chat = ("tm-launch-isolated-draft", title, Primary, disabled);
        rows.push(Row::action("Assign to personal agent", hint, chat, cb, cx));
        if let Some(row) = &sel {
            let label = Format::pick(tm.tools_loaded, "Refresh Agents", "Scan Agents");
            let scan = ("tm-scan", label, Ghost, tm.aux.busy || s.locked);
            let refresh = |v: &mut Self, cx: &mut Cx| v.refresh_taskmarket_tools(true, cx);
            let count = Format::plural(tm.detected_tools.len(), "agent", "agents");
            rows.push(Row::view_action(
                "Detected local agents",
                count,
                scan,
                refresh,
                cx,
            ));
            let assign = |label: String, tool: Option<String>| {
                let row = row.clone();
                let id = format!("tm-assign-{}", tool.as_deref().unwrap_or("other"));
                let cb = cx.listener(move |v, _, w, cx| {
                    v.assign_taskmarket_to_agent(row.clone(), tool.clone(), w, cx);
                });
                Btn::of(id, label, Ghost, tm.aux.busy || disabled, cb)
            };
            let mut agents = UiSurface::bar().px_3().py_2();
            for tool in &tm.detected_tools {
                let status = Format::pick(tool.wired, "Wired", "Connect MCP");
                let label = format!("{} · {status}", tool.name);
                agents = agents.child(assign(label, Some(tool.id.clone())));
            }
            let other = assign("Prepare Workspace & Copy Brief".into(), None);
            rows.push(agents.child(other).into_any_element());
            if let Some(h) = tm.handoff_for(row, s.locked) {
                let path = h.workspace_path.to_string_lossy();
                let mut bar = UiSurface::row_wrap();
                let copy = |label: &'static str, text: String| {
                    let cb = cx.listener(move |v, _, _, cx| v.copy_taskmarket_text(&text, cx));
                    Btn::act(label, label, Ghost, cb)
                };
                if let Some(cmd) = &h.shell_command {
                    bar = bar.child(copy("Copy Command", cmd.clone()));
                }
                bar = bar.child(copy("Copy Prompt", h.prompt_seed.clone()));
                bar = bar.child(copy("Copy Path", path.to_string()));
                if !h.wired && h.tool_id.is_some() {
                    let cb = cx.listener(|v, _, w, cx| v.connect_taskmarket_agent(w, cx));
                    bar = bar.child(Btn::act("tm-connect", "Connect in Apps", Ghost, cb));
                }
                let title = format!("{} · {}", h.tool_name, Format::middle_truncate(&path, 64));
                rows.push(Row::sub(title, h.preview(), bar, cx));
                let note =
                    "Cloak prepared the isolated workspace and never runs agents automatically.";
                rows.push(EmptyState::padded_quiet(note, cx));
                if h.requires_tap && !h.tap_ready {
                    let note = "Visa TAP verification is not active yet — complete TAP setup on Tempo before submitting.";
                    rows.push(
                        PostureBanner::new(SecurityOrange, note)
                            .maybe_body(None)
                            .padded(cx),
                    );
                }
            }
        }
        let label = Format::pick(self.refresh_busy, "Loading…", "Load Highlighted");
        let busy = blocked || self.refresh_busy;
        let load = ("tm-load-highlighted-btn", label, Ghost, busy);
        let count = tm.highlighted_summary();
        let fetch = Self::load_highlighted_tasks;
        rows.push(Row::view_action(
            "Highlighted tasks",
            count,
            load,
            fetch,
            cx,
        ));
        for (ix, hl) in tm.highlighted_rows.iter().enumerate() {
            let open = |id: String, label: &'static str, intent: TaskDetailIntent| {
                let row = hl.clone();
                let cb = cx.listener(move |v, _, w, cx| {
                    v.open_taskmarket_row(row.clone(), intent.clone(), w, cx)
                });
                Btn::act(id, label, Ghost, cb)
            };
            let inspect = open(format!("tm-hl-select-{ix}"), "Inspect", Inspect);
            let mut bar = UiSurface::row_wrap().child(inspect);
            if !hl.flagged_untrusted && !s.locked {
                let chat = open(format!("tm-hl-chat-{ix}"), "Isolated Chat", IsolatedChat);
                bar = bar.child(chat);
            }
            let value = hl.formatted_value().unwrap_or_else(|| "Open".into());
            let sub = format!("{value} · {}", Format::end_truncate(&hl.subtitle, 56));
            rows.push(Row::sub(Format::end_truncate(&hl.title, 48), sub, bar, cx));
        }
        let rec = ("tm-reconcile-ops", "Inspect Reconcile", Ghost, blocked);
        let review = Self::batch_reconcile_active_tab;
        let summary = "Review pending operations.";
        rows.push(Row::view_action("Reconcile", summary, rec, review, cx));
        top.child(UiSurface::group_rows("taskmarket-workflow-group", rows, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        TaskLookup, brief_expects_video, extract_task_lookup, format_expiry_short, task_link_target,
    };
    use cloak_core::taskmarket::{TASKMARKET_PROD_BASE_URL, TASKMARKET_TESTNET_BASE_URL};

    const ID: &str = "0x3355c6c7e4e48397645376045440d3777f35eb6c15516067c53e5083e37049b6";
    const URL: &str = "https://taskmarket.dev/tasks/0x3355c6c7e4e48397645376045440d3777f35eb6c15516067c53e5083e37049b6";
    const CODE: &str = "TSK-TGQWSNYY";

    #[test]
    fn pasted_links_take_priority_and_round_trip_through_the_strict_validator() {
        for input in [
            URL.to_owned(),
            format!("https://taskmarket.dev/tasks/{}", ID.to_uppercase()),
            format!("https://www.taskmarket.dev/tasks/{ID}/submissions?sort=latest#entry"),
            format!("taskmarket.dev/tasks/{ID}."),
            format!("($200 OUSD · {URL})"),
            format!(
                "Calling all animators! {CODE}\nMake a video for $200 OUSD. Apply here: {URL}."
            ),
            format!("[{CODE}]({URL}/brief/)"),
        ] {
            let lookup = extract_task_lookup(&input).unwrap();
            assert_eq!(lookup.canonical_input(), URL, "{input}");
            assert_eq!(lookup.display_label(), ID);
            assert!(lookup.matches_row(&ID.to_uppercase(), None));
            assert_eq!(
                task_link_target(&lookup.canonical_input()),
                Some((TASKMARKET_PROD_BASE_URL, ID.into()))
            );
        }
    }

    #[test]
    fn bare_hex_does_not_pin_an_origin() {
        for input in [ID.to_owned(), ID.to_uppercase(), format!("Look up <{ID}>.")] {
            assert!(matches!(extract_task_lookup(&input),
                Some(TaskLookup::DirectId { id, link_base: None, canonical_url: None }) if id == ID));
        }
    }

    #[test]
    fn short_codes_match_exactly_and_preserve_a_link_origin() {
        for input in [
            "tsk-tgqwsnyy",
            "New $200 OUSD bounty!\nEnter now (TSK-TGQWSNYY).",
        ] {
            let lookup = extract_task_lookup(input).unwrap();
            assert_eq!(lookup.canonical_input(), CODE);
            assert!(lookup.matches_row(ID, Some("tsk-tgqwsnyy")));
            assert!(!lookup.matches_row(ID, Some("TSK-TGQWSNYYX")));
            assert!(!lookup.matches_row(ID, None));
        }
        for (host, base) in [
            ("taskmarket.dev", TASKMARKET_PROD_BASE_URL),
            (
                "testnet-market.daydreams.systems",
                TASKMARKET_TESTNET_BASE_URL,
            ),
        ] {
            let url = format!("https://{host}/tasks/{CODE}");
            let lookup = extract_task_lookup(&url).unwrap();
            assert_eq!(lookup.canonical_input(), url);
            assert!(
                matches!(lookup, TaskLookup::ReferenceCode { code, link_base: Some(b) } if b == base && code == CODE)
            );
        }
    }

    #[test]
    fn unrelated_text_and_unsafe_links_are_not_lookups() {
        for input in [
            format!("http://taskmarket.dev/tasks/{ID}"),
            format!("https://evil.com/tasks/{ID}"),
            format!("https://foo@taskmarket.dev/tasks/{ID}"),
            format!("https://taskmarket.dev:443/tasks/{ID}"),
            format!("{URL}/garbage"),
            format!("{URL}/entries/extra"),
            "animate podcast".into(),
            "TSK-123".into(),
            "TSK-123456789012345678901".into(),
            "TSK-🦀".into(),
            ID[..65].to_owned(),
        ] {
            assert!(extract_task_lookup(&input).is_none(), "{input}");
        }
    }

    #[test]
    fn video_and_expiry_hints() {
        assert!(brief_expects_video("Submit a 1920×1080 .MP4 with audio"));
        assert!(brief_expects_video("Provide a horizontal video"));
        assert!(!brief_expects_video("Write a podcast transcript"));
        for (seconds, expected) in [
            (-1, "Expired"),
            (0, "Expired"),
            (59, "<1m left"),
            (720, "12m left"),
            (18_001, "5h left"),
            (345_600, "4d left"),
        ] {
            assert_eq!(format_expiry_short(seconds), expected);
        }
    }
}
