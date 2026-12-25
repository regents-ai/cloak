//! Owner-only forecast journal. Never projected into a worker, transcript, notes or IPC.
mod forecast;
pub mod replay;
mod store;

use super::workspace_agent::{ConversationThread, WorkspaceMessage};
use crate::service::{DesktopService, ServiceInner, broadcast_workspace_update};
use chrono::{DateTime, FixedOffset, Local, Utc};
use forecast::Forecast;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

#[derive(Clone, Serialize, Deserialize)]
struct Source {
    thread: String,
    message: u64,
    digest: [u8; 32],
    sent: DateTime<FixedOffset>,
    queued: bool,
}

pub fn eligible(t: &ConversationThread) -> bool {
    t.saved
        && !t.exclude_personal_context
        && t.return_destination.is_none()
        && t.work_task_id.is_none()
        && t.work_source_context.is_none()
        && t.persistence_error.is_none()
        && t.save.last_save_error.is_none()
}

fn available(g: &ServiceInner) -> bool {
    !g.meta.locked && !g.workspace_agent.paranoid_mode && !g.door_gateway.is_paranoid_enabled()
}

impl Source {
    fn message<'a>(&self, g: &'a ServiceInner) -> Option<&'a WorkspaceMessage> {
        let wa = &g.workspace_agent;
        if !available(g) || wa.gate_store.is_tombstoned(&self.thread) {
            return None;
        }
        let t = wa.thread_by_id(&self.thread)?;
        if !eligible(t) || t.save.sent_files.contains_key(&self.message) {
            return None;
        }
        t.messages.iter().find(|m| {
            m.id == self.message
                && m.role == "user"
                && !m.streaming
                && self.digest == <[u8; 32]>::from(Sha256::digest(m.content.as_bytes()))
        })
    }
}

#[derive(Serialize, Deserialize)]
enum Event {
    Saved { source: Source, call: Forecast },
    Reversed(DateTime<Utc>),
    Invalidated(DateTime<Utc>),
    Corrected(DateTime<Utc>, bool),
    Reviewed,
}

struct Record {
    id: Uuid,
    version: Uuid,
    source: Source,
    call: Forecast,
    revisions: Vec<(DateTime<Utc>, &'static str)>,
    current: Option<bool>,
    unread: bool,
}

impl Record {
    fn new(id: Uuid, version: Uuid, source: Source, call: Forecast) -> Self {
        Self {
            id,
            version,
            source,
            current: Some(call.yes),
            call,
            revisions: Vec::new(),
            unread: true,
        }
    }
    fn apply(&mut self, version: Uuid, event: Event) -> Result<(), String> {
        match event {
            Event::Reversed(time) => {
                let yes = !self.current.ok_or("This forecast was withdrawn.")?;
                self.current = Some(yes);
                self.revisions.push((time, side(yes)));
            }
            Event::Invalidated(time) if self.current.is_some() => {
                self.current = None;
                self.revisions.push((time, "Withdrawn"));
            }
            Event::Corrected(time, yes) if self.current.is_none() => {
                self.current = Some(yes);
                self.revisions.push((
                    time,
                    if yes {
                        "Corrected to Yes"
                    } else {
                        "Corrected to No"
                    },
                ));
            }
            Event::Reviewed => self.unread = false,
            _ => return Err("This forecast needs review.".into()),
        }
        if !matches!(event, Event::Reviewed) {
            self.unread = true;
        }
        self.version = version;
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct Quill {
    discover: BTreeSet<String>,
    pending: BTreeMap<String, (u64, Source)>,
    suggestions: BTreeMap<String, Record>,
    journal: Option<Vec<Record>>,
    paused: bool,
    cleanup_failed: bool,
}

pub struct Prediction {
    pub id: Uuid,
    pub version: Uuid,
    pub thread: String,
    pub title: String,
    pub statement: String,
    pub source: String,
    pub history: String,
    pub invalidated: bool,
    pub unread: bool,
}

pub struct QuillView {
    pub thread: String,
    pub chat: String,
    pub eligible: bool,
    pub discover: bool,
    pub enabled_chats: usize,
    pub paused: bool,
    pub open: bool,
    pub records: Vec<Prediction>,
    pub cleanup_failed: bool,
}

#[derive(Clone, Copy)]
pub enum Edit {
    Reverse,
    Invalidate,
    Correct(bool),
    Review,
    Forget,
}

#[derive(Clone)]
pub enum QuillAction {
    Discover(String, bool),
    Pause(bool),
    Open,
    Close,
    Save(Uuid),
    Dismiss(Uuid),
    Edit(Uuid, Uuid, Edit),
}

fn side(yes: bool) -> &'static str {
    if yes { "Yes" } else { "No" }
}

impl Record {
    fn view(&self, g: &ServiceInner) -> Option<Prediction> {
        let src = &self.source;
        let msg = src.message(g)?;
        let t = g.workspace_agent.thread_by_id(&src.thread)?;
        let quote = forecast::sentence(&msg.content, self.call.sentence)?;
        let mut history = format!("First call · {}", side(self.call.yes));
        for (at, change) in &self.revisions {
            history.push_str(&format!(
                "  →  {change} · {}",
                at.with_timezone(&Local).format("%b %e, %Y %H:%M")
            ));
        }
        Some(Prediction {
            id: self.id,
            version: self.version,
            thread: src.thread.clone(),
            title: format!(
                "{} public by {}?  ·  {}",
                self.call.subject,
                self.call.by.format("%b %e, %Y"),
                self.current.map(side).unwrap_or("Withdrawn")
            ),
            statement: format!("“{quote}”"),
            source: format!(
                "{}  ·  {}  ·  {}",
                t.title,
                src.sent.format("%b %e, %Y %H:%M:%S %:z"),
                if src.queued {
                    "Queued message"
                } else {
                    "Your message"
                }
            ),
            history,
            invalidated: self.current.is_none(),
            unread: self.unread,
        })
    }
}

// Keep only a source reference between actual dispatch and the durable reply.
pub(crate) fn sent(
    g: &mut ServiceInner,
    thread: &str,
    run: u64,
    m: &WorkspaceMessage,
    queued: bool,
    has_files: bool,
) {
    g.skycloak.quill.suggestions.remove(thread);
    if has_files
        || !g.skycloak.quill.discover.contains(thread)
        || g.skycloak.quill.paused
        || !available(g)
        || !g.workspace_agent.thread_by_id(thread).is_some_and(eligible)
        || m.role != "user"
        || m.content.len() > 640
    {
        return;
    }
    let q = &mut g.skycloak.quill;
    q.pending.insert(
        thread.into(),
        (
            run,
            Source {
                thread: thread.into(),
                message: m.id,
                digest: Sha256::digest(m.content.as_bytes()).into(),
                sent: Local::now().fixed_offset(),
                queued,
            },
        ),
    );
}

pub(crate) fn finish(g: &mut ServiceInner, thread: &str, run: u64, success: bool) {
    let q = &mut g.skycloak.quill;
    if q.pending.get(thread).is_none_or(|p| p.0 != run) {
        return;
    }
    let Some((_, src)) = q.pending.remove(thread) else {
        return;
    };
    if !success || q.paused || !q.discover.contains(thread) {
        return;
    }
    let Some(message) = src.message(g) else {
        return;
    };
    if let Some(call) = forecast::suggest(&message.content, src.sent) {
        let id = Uuid::new_v4();
        g.skycloak
            .quill
            .suggestions
            .insert(thread.into(), Record::new(id, id, src, call));
    }
}

// Reconcile committed source removals before any journal presentation, including after a crash.
fn read_journal(g: &ServiceInner, removed: Option<&str>) -> Result<Vec<Record>, String> {
    let wa = &g.workspace_agent;
    let mut entries = store::read(&wa.workspace_root)?;
    let mut stale = Vec::new();
    entries.retain(|item| {
        let id = &item.source.thread;
        let erased = removed == Some(id)
            || wa.gate_store.is_tombstoned(id)
            // Becoming temporary removes the chat file without a deletion marker.
            // Only treat its absence as final after an error-free history scan.
            || (available(g) && wa.thread_by_id(id).is_none()
                && wa.gate_store.load_errors().is_empty()
                && wa.gate_store.loaded_session(id).is_none())
            || wa.thread_by_id(id).is_some_and(|t| {
                available(g) && (!t.saved || (eligible(t) && item.source.message(g).is_none()))
            });
        if erased {
            stale.push(item.id)
        }
        !erased
    });
    store::forget(&wa.workspace_root, &stale)?;
    Ok(entries)
}

pub(crate) fn remove_thread(g: &mut ServiceInner, thread: &str) {
    let q = &mut g.skycloak.quill;
    q.discover.remove(thread);
    q.suggestions.remove(thread);
    q.pending.remove(thread);
    let open = q.journal.take().is_some();
    if !available(g) {
        // The next explicit open reconciles committed removals before showing anything.
        return;
    }
    let result = read_journal(g, Some(thread));
    g.skycloak.quill.cleanup_failed = result.is_err();
    if open {
        g.skycloak.quill.journal = result.ok()
    }
}

impl DesktopService {
    pub fn quill_discovering(&self, thread: &str) -> bool {
        let g = self.lock_inner();
        let q = &g.skycloak.quill;
        !q.paused && q.discover.contains(thread) && available(&g)
    }

    pub fn quill_suggestion(&self, thread: &str) -> Option<Prediction> {
        let g = self.lock_inner();
        g.skycloak.quill.suggestions.get(thread)?.view(&g)
    }

    pub fn quill_view(&self) -> Option<QuillView> {
        let g = self.lock_inner();
        if !available(&g) {
            return None;
        }
        let q = &g.skycloak.quill;
        let id = &g.workspace_agent.active_thread_id;
        let t = g.workspace_agent.thread_by_id(id)?;
        Some(QuillView {
            thread: id.clone(),
            chat: t.title.clone(),
            eligible: eligible(t),
            discover: q.discover.contains(id),
            enabled_chats: q.discover.len(),
            paused: q.paused,
            open: q.journal.is_some(),
            records: q
                .journal
                .iter()
                .flatten()
                .rev()
                .filter_map(|r| r.view(&g))
                .collect(),
            cleanup_failed: q.cleanup_failed,
        })
    }

    pub fn quill_action(&self, action: QuillAction) -> Result<(), String> {
        let mut g = self.lock_chat_history();
        if !available(&g) {
            return Err("Unlock Cloak and leave Paranoid Mode to use Quill.".into());
        }
        let root = g.workspace_agent.workspace_root.clone();
        let stale = "This forecast changed. Open memory to review it.";
        match action {
            QuillAction::Discover(id, on) => {
                if g.workspace_agent.active_thread_id != id
                    || (on && !g.workspace_agent.thread_by_id(&id).is_some_and(eligible))
                {
                    return Err("Select a saved personal chat to use Discover.".into());
                }
                let q = &mut g.skycloak.quill;
                if on {
                    q.discover.insert(id);
                } else {
                    q.discover.remove(&id);
                    q.pending.remove(&id);
                    q.suggestions.remove(&id);
                }
            }
            QuillAction::Pause(paused) => {
                let q = &mut g.skycloak.quill;
                q.paused = paused;
                if paused {
                    q.pending.clear();
                    q.suggestions.clear()
                }
            }
            QuillAction::Open => {
                g.skycloak.quill.journal = None;
                let records = read_journal(&g, None)?;
                g.skycloak.quill.journal = Some(records);
                g.skycloak.quill.cleanup_failed = false;
            }
            QuillAction::Close => g.skycloak.quill.journal = None,
            QuillAction::Save(id) | QuillAction::Dismiss(id) => {
                let q = &g.skycloak.quill;
                let item = q.suggestions.values().find(|r| r.id == id).ok_or(stale)?;
                let thread = item.source.thread.clone();
                if matches!(action, QuillAction::Save(_)) {
                    if q.paused
                        || !q.discover.contains(&thread)
                        || item.source.message(&g).is_none()
                    {
                        return Err(stale.into());
                    }
                    let event = Event::Saved {
                        source: item.source.clone(),
                        call: item.call.clone(),
                    };
                    let version = store::write(&root, id, None, &event)?;
                    let mut saved = g.skycloak.quill.suggestions.remove(&thread).ok_or(stale)?;
                    saved.version = version;
                    if let Some(items) = &mut g.skycloak.quill.journal {
                        items.push(saved)
                    }
                } else {
                    g.skycloak.quill.suggestions.remove(&thread);
                }
            }
            QuillAction::Edit(id, prior, edit) => {
                let entries = g.skycloak.quill.journal.as_ref().ok_or(stale)?;
                let i = entries
                    .iter()
                    .position(|r| {
                        r.id == id && r.version == prior && r.source.message(&g).is_some()
                    })
                    .ok_or(stale)?;
                let records = g.skycloak.quill.journal.as_mut().ok_or(stale)?;
                let record = &mut records[i];
                let event = match edit {
                    Edit::Forget => None,
                    Edit::Review if record.unread => Some(Event::Reviewed),
                    Edit::Reverse if record.current.is_some() => Some(Event::Reversed(Utc::now())),
                    Edit::Invalidate if record.current.is_some() => {
                        Some(Event::Invalidated(Utc::now()))
                    }
                    Edit::Correct(yes) if record.current.is_none() => {
                        Some(Event::Corrected(Utc::now(), yes))
                    }
                    _ => return Err(stale.into()),
                };
                if let Some(event) = event {
                    let version = store::write(&root, id, Some(prior), &event)?;
                    record.apply(version, event)?;
                } else {
                    store::forget(&root, &[id])?;
                    records.remove(i);
                }
            }
        }
        broadcast_workspace_update(&mut g, None);
        Ok(())
    }
}
