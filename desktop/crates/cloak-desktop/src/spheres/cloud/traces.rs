use super::state::{CloudPostureStamp, CloudUiState};
use crate::workspace::WorkspaceWindow;
use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use cloak_core::app_platform::read_bounded_json;
use cloak_core::storage::{read_bounded_regular_file_if_present, reject_symlink_path};
use cloak_core::{
    CloakConfig, PrivacyShield, RedactionMap, make_owner_only_dir, write_owner_only_atomically,
};
use cloak_desktop_service::{ChatMode, ConversationThread, DesktopService};
use cloak_ui_kit::{Btn, Format, UiSurface};
use gpui_kit::component::button::Button;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::Path;
use std::sync::Arc;
use uuid::Uuid;

const MAX_BYTES: u64 = 64 * 1024 * 1024;
const FOLDER_ERROR: &str = "Check the Traces folder’s permissions and free space, then try again.";

pub(super) type TraceList = Result<BTreeMap<String, String>, &'static str>;

fn is_chat_id(id: &str) -> bool {
    id.strip_prefix("thr-")
        .is_some_and(|hex| hex.len() == 10 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        || Uuid::parse_str(id).is_ok_and(|uuid| uuid.to_string() == id)
}

fn current_chat(service: &DesktopService) -> Option<Arc<ConversationThread>> {
    let ws = service.workspace_agent_snapshot();
    let chat = ws.active_thread?;
    let route = chat
        .locked_route
        .as_ref()
        .map_or(&chat.selected_route_id, |r| &r.route_id);
    (!ws.paranoid_mode
        && chat.saved
        && chat.gate_store_seq > 0
        && chat.mode == ChatMode::Ask
        && route == "near"
        && is_chat_id(&chat.id)
        && !service.chat_get_thread(&chat.id)?.has_pending_save)
        .then_some(chat)
}

fn turns(chat: &ConversationThread) -> impl Iterator<Item = (&str, &str, &str)> {
    let models: HashMap<_, _> = chat
        .turn_receipts
        .iter()
        .filter(|r| r.route_id == "near" && r.requested_model.is_some())
        .map(|r| (r.turn_id.as_str(), r.answering_model.as_str()))
        .collect();
    chat.messages.windows(2).filter_map(move |pair| {
        let (user, reply) = (&pair[0], &pair[1]);
        let model = *models.get(format!("turn-{}", reply.id).as_str())?;
        (user.role == "user"
            && reply.role == "assistant"
            && user.id.checked_add(1) == Some(reply.id)
            && pair.iter().all(|m| {
                m.mode == ChatMode::Ask
                    && !m.streaming
                    && m.completion_status.is_none()
                    && !m.content.trim().is_empty()
            }))
        .then_some((user.content.trim(), reply.content.trim(), model))
    })
}

fn encode(service: &DesktopService, chat: &ConversationThread) -> Result<Vec<u8>, &'static str> {
    let invalid = "Open a saved NEAR chat with a completed reply and try again.";
    let mut eligible = turns(chat).peekable();
    let model = eligible.peek().ok_or(invalid)?.2;
    let created = &chat.messages.first().ok_or(invalid)?.created_at;
    let start = created
        .parse::<DateTime<Utc>>()
        .unwrap_or_else(|_| Utc::now());
    let mut records = vec![json!({"role": "meta", "source": "cloak", "model": model})];
    for (sent, reply, _) in eligible {
        for (role, content) in [("user", sent), ("assistant", reply)] {
            let step = TimeDelta::seconds(records.len() as i64 - 1);
            let time = start.checked_add_signed(step).ok_or(invalid)?;
            let timestamp = time.to_rfc3339_opts(SecondsFormat::Secs, true);
            records.push(json!({ "role": role, "content": content, "timestamp": timestamp }));
        }
    }
    // Saved chats contain display text, including restored aliases. Mask both sides again.
    let config = service.data_dir().join("config.json");
    let mut policy = read_bounded_json::<CloakConfig>(&config, 2 * 1024 * 1024)
        .map_err(|_| "Check this profile’s privacy settings and try again.")?
        .unwrap_or_default()
        .privacy_shield_policy();
    policy.block_secrets = true;
    policy.mask_entities = true;
    let input = serde_json::to_vec(&json!({"messages": records})).map_err(|_| invalid)?;
    let masked = PrivacyShield::protect_request_json(&input, &mut RedactionMap::new(), &policy)
        .map_err(|_| "Privacy Shield blocked this export. Review the chat and try again.")?;
    let output: Value = serde_json::from_slice(&masked.data).map_err(|_| invalid)?;
    let bytes = serde_json::to_vec_pretty(&output["messages"]).map_err(|_| invalid)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("This trace exceeds 64 MB. Choose a shorter chat.");
    }
    Ok(bytes)
}

fn trace_file(path: &Path) -> Option<(String, String)> {
    let id = path.file_name()?.to_str()?.strip_suffix(".json")?;
    if !is_chat_id(id) {
        return None;
    }
    let bytes = read_bounded_regular_file_if_present(path, MAX_BYTES, "NEAR trace").ok()??;
    let records: Vec<Value> = serde_json::from_slice(&bytes).ok()?;
    if records.first()?["role"] != "meta" || records[0]["source"] != "cloak" {
        return None;
    }
    let turns = records.iter().filter(|r| r["role"] == "assistant").count();
    let count = Format::plural(turns, "turn", "turns");
    Some((id.into(), format!("{id} · {count} · {} bytes", bytes.len())))
}

#[derive(Clone)]
enum TraceAction {
    Refresh,
    Folder,
    Export(Arc<ConversationThread>),
    Remove(String),
}

use TraceAction::{Export, Folder, Refresh, Remove};

fn apply(service: &DesktopService, action: TraceAction, stamp: CloudPostureStamp) -> TraceList {
    let dir = service.data_dir().join("Traces");
    reject_symlink_path(&dir).map_err(|_| FOLDER_ERROR)?;
    let current = || service.snapshot().is_ok_and(|s| stamp.matches_session(&s));
    let changed = "The chat or session changed. Refresh and try again.";
    if !current() {
        return Err(changed);
    }
    match action {
        Refresh => {}
        Folder => make_owner_only_dir(&dir).map_err(|_| FOLDER_ERROR)?,
        Export(chat) => {
            let path = dir.join(format!("{}.json", chat.id));
            let bytes = encode(service, &chat)?;
            reject_symlink_path(&path).map_err(|_| FOLDER_ERROR)?;
            if path.try_exists().map_err(|_| FOLDER_ERROR)? && trace_file(&path).is_none() {
                return Err("Move the conflicting file out of Traces and try again.");
            }
            let active = current_chat(service).ok_or(changed)?;
            if !Arc::ptr_eq(&chat, &active) || !current() {
                return Err(changed);
            }
            write_owner_only_atomically(&path, &bytes).map_err(|_| FOLDER_ERROR)?;
        }
        Remove(id) => {
            let path = dir.join(format!("{id}.json"));
            if trace_file(&path).is_none() || !current() {
                return Err(changed);
            }
            fs::remove_file(path).map_err(|_| FOLDER_ERROR)?;
        }
    }
    let mut files = BTreeMap::new();
    if dir.try_exists().map_err(|_| FOLDER_ERROR)? {
        for entry in fs::read_dir(dir).map_err(|_| FOLDER_ERROR)? {
            files.extend(trace_file(&entry.map_err(|_| FOLDER_ERROR)?.path()));
        }
    }
    Ok(files)
}

impl WorkspaceWindow {
    fn run_trace(&self, action: TraceAction, stamp: CloudPostureStamp, cx: &mut Context<Self>) {
        if self.live_cloud_stamp(cx) != Some(stamp) || self.is_any_break_ui_active(cx) {
            return;
        }
        self.update_cloud_ui(cx, |ui| ui.near_traces_busy = true);
        let service = self.service.clone();
        let open = matches!(action, Folder);
        cx.spawn(async move |weak, cx| {
            let mut result = cx
                .background_spawn(async move { apply(&service, action, stamp) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let live =
                    this.live_cloud_stamp(cx) == Some(stamp) && !this.is_any_break_ui_active(cx);
                if live && open && result.is_ok() {
                    let folder = this.service.data_dir().join("Traces");
                    if reject_symlink_path(&folder).is_ok() && folder.is_dir() {
                        cx.open_with_system(&folder);
                    } else {
                        result = Err(FOLDER_ERROR);
                    }
                }
                this.update_cloud_ui(cx, |ui| {
                    ui.near_traces_busy = false;
                    ui.near_exports = live.then_some(result);
                });
            });
        })
        .detach();
    }

    pub(super) fn render_near_exports(
        &self,
        ui: &CloudUiState,
        stamp: CloudPostureStamp,
        cx: &mut Context<Self>,
    ) -> Div {
        if ui.near_exports.is_none() && !ui.near_traces_busy {
            self.run_trace(Refresh, stamp, cx);
        }
        let button = |id: &str, label: &'static str, action: TraceAction, kind: Btn| -> Button {
            let id = format!("near-{id}");
            Btn::of(id, label, kind, ui.near_traces_busy, cx.listener(move |this, _, window, cx| {
                let (title, detail) = match &action {
                    Export(chat) => {
                        let count = Format::plural(turns(chat).count(), "turn", "turns");
                        (
                            format!("Export {count} from {}?", chat.id),
                            "Save masked NEAR questions and replies as unencrypted text in this profile’s Traces folder. \
                             This replaces any previous export. Nothing is uploaded. Sharing stays unchanged.",
                        )
                    }
                    Remove(id) => (format!("Remove the trace for {id}?"), "The original chat stays in Cloak."),
                    _ => return this.run_trace(action.clone(), stamp, cx),
                };
                let prompt = window.prompt(PromptLevel::Warning, &title, Some(detail), &["Cancel", label], cx);
                let action = action.clone();
                cx.spawn(async move |weak, cx| {
                    if matches!(prompt.await, Ok(1)) {
                        let _ = weak.update(cx, |this, cx| this.run_trace(action, stamp, cx));
                    }
                })
                .detach();
            }))
        };
        let refresh = Format::pick(
            matches!(ui.near_exports, Some(Err(_))),
            "Retry List",
            "Refresh",
        );
        let mut bar = UiSurface::row_wrap()
            .child(button("refresh", refresh, Refresh, Btn::Ghost))
            .child(button("folder", "Open Folder", Folder, Btn::Ghost));
        let mut panel = UiSurface::col().child(UiSurface::quiet("Local NEAR chat traces", cx));
        if let Some(chat) = current_chat(&self.service).filter(|chat| turns(chat).next().is_some())
        {
            let label = format!("Current chat · {} · {}", chat.title, chat.id);
            panel = panel.child(UiSurface::selectable_text("near-current-chat", label, cx));
            bar = bar.child(button("export", "Export", Export(chat), Btn::Primary));
        } else {
            panel = panel.child(UiSurface::quiet(
                "Open a saved NEAR chat with a completed reply to export it.",
                cx,
            ));
        }
        panel = panel.child(bar);
        match &ui.near_exports {
            None => panel.child(UiSurface::quiet("Loading traces…", cx)),
            Some(Err(message)) => panel.child(UiSurface::selectable_text(
                "near-export-error",
                *message,
                cx,
            )),
            Some(Ok(files)) if files.is_empty() => {
                panel.child(UiSurface::quiet("No exported traces.", cx))
            }
            Some(Ok(files)) => panel.children(files.iter().map(|(id, info)| {
                let key = format!("remove-{id}");
                let remove = button(&key, "Remove", Remove(id.clone()), Btn::Danger);
                UiSurface::row_wrap()
                    .child(UiSurface::selectable_text(format!("near-file-{id}"), info, cx).flex_1())
                    .child(remove.accessibility_label(format!("Remove trace for {info}")))
            })),
        }
    }
}
